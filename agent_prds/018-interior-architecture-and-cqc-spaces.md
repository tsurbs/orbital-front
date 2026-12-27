# PRD 018: Single-Level Indoor Spaces, Walk-In Buildings, Covered Passageways & CQC Corners

## 1. Vision & Scope

Elevate **ORBITAL FRONT**'s ground combat from open outdoor bowls into dense, dynamic *Star Wars: Battlefront*-style close-quarters combined-arms arenas packed with **walk-in buildings, interior rooms, 90° hallway corners, skylit covered passageways, urban alley blocks, and overhead air-strike shelter**—adapted procedurally to every seeded map's archetype and biome.

### Confirmed Phase 1 Scope Decisions
- **Single-Level Foundation First**: Ground-floor walk-in interiors, doorways, firing embrasures, covered corridors, urban alleys, courtyard cloisters, and solid overhead roofs (leaving walkable 2nd-story ramps/rooftops/skybridges for a clean follow-up phase on top of the exact same `ArchBox` engine).
- **All 5 Seeded Archetypes Elevated**: Every existing terrain archetype (`CanyonCitadel`, `CalderaBasin`, `TwinRidges`, `Archipelago`, `MountainPass`) gets a tailored symmetrical architectural grammar skinned to its biome (`RedCanyon`, `CryoTundra`, `VolcanicAsh`, `VerdantHigh`, `DuskSaltFlat`).
- **Thermal Frag Corner-Banking**: Grenades (`ProjectileKind::Grenade`) bounce crisply off interior walls and hallway bulkheads before detonating on fuse for authentic corridor clearing.
- **Modest Binary Cap Flexibility**: Maintain `0` external crates, `>= 400 FPS` @ `1280×720`, and zero extra `MeshId`s (reusing GPU-instanced `Cube`, `Cylinder`, and `BlasterBolt` meshes), bumping the CI binary cap modestly from `550 KiB` -> `600 KiB` (`614,400 B`) if needed.

---

## 2. Engine Foundations (`src/world/architecture.rs`, `src/world/mod.rs`)

### 2.1 Local-Frame Compound Colliders (`BuildingInstance` + `ArchBox`)
Every walk-in building, covered passageway, alley block, or courtyard cloister is represented as a **`BuildingInstance`** positioned at `(origin: Vec3, yaw: f32)` with a tight broadphase `world_aabb: Aabb` and a contiguous slice (`box_start..box_start + box_len`) into `World::arch_boxes`:

- `ArchBoxKind::SolidWall`: Blocks infantry, hover tanks, starfighters, projectiles, LOS, and 3P camera spring-arm.
- `ArchBoxKind::FloorDeck`: Crisp dead-flat interior duracrete floor slab (`top_y = max.y`), plus overhead roofs that block upward jump/jetpack head-bonk (`bot_y = min.y`), block air-to-ground projectiles, and cast directional PCF shadows.
- `ArchBoxKind::WindowSlit`: Waist-high embrasure sill (`y = 0.0..1.18 m`): blocks infantry movement while permitting eye-level firing and `has_line_of_sight` right through the armored firing port.

All collision, LOS, projectile, and camera queries first reject against `world_aabb`, then transform the point or ray once into building-local space via `inv_rot = Quat::from_rotation_y(-yaw)`—giving exact wall thicknesses (`0.6–0.9 m`), crisp `3.6–4.4 m` doorways, and true 90° corners at any seeded `map.axis_yaw` with zero AABB inflation.

### 2.2 Swept Segment Projectiles & Grenade Corner-Banking (`src/sim/combat.rs`)
- Upgrade structure projectile tests from point-in-box `contains_point(next_pos)` to swept segment raycast `World::raycast_solid_hit(prev_pos, next_pos) -> Option<(Vec3, Vec3)>` across both `structures` and `buildings`.
- Prevents `265–640 m/s` bolts from tunneling through thin interior walls and guarantees overhead roofs detonate starfighter strafing fire safely above infantry indoors.
- When `ProjectileKind::Grenade` hits a vertical wall (`|normal.y| < 0.65`) with remaining fuse (`ttl > 0.15`), reflect velocity (`v.reflect(n) * 0.46`) so Troopers can bank Thermal Frags around corridor corners.

### 2.3 3rd-Person Camera Spring-Arm Pullback (`src/sim/mod.rs`)
- Add `World::raycast_camera_fraction(pivot, desired_eye) -> f32` testing `SolidWall` and `FloorDeck` roofs + tall structures.
- Pulls the 3rd-person infantry camera forward cleanly (`0.34 m` surface margin > `0.25 m` near clip plane) with fast pull-in (`42.0/s`) on obstruction and smooth damped pull-out (`10.0/s`) when stepping back outdoors—eliminating indoor wall and ceiling clipping.

---

## 3. Five Single-Level Procedural Architectural Modules

All rendered pieces batch into existing GPU-instanced draw calls (`MeshId::Cube` with `detail_id = 2.0` procedural armor plating seams, `MeshId::Cylinder`, and `MeshId::BlasterBolt` emissive trim) plus distance-prioritized interior `PointLight`s:

1. **Walk-In Command Bunker (`18 × 14 m`, `4.6 m` ceiling)**: Wide twin front firing embrasures (`WindowSlit`), 3 wide blast doorways (left, right, rear — `3.6–4.0 m`), central interior cover pillar creating an interior corner duel, roof parapet deck blocking air strikes, glowing ceiling bar + interior `PointLight`.
2. **Covered Tactical Passageway (`30 × 7.6 m`, `4.6 m` ceiling)**: Open `4.4 m` end portals, central side breach doorway, battlefield-facing viewport slits, **two staggered interior 90° bulkhead baffles** eliminating long tunnel sniping, skylight-slotted overhead roof ribs casting dramatic sunlight stripes, and dual interior `PointLight`s.
3. **Urban Alley Compound (`22 × 20 m`)**: Three offset single-level walk-in garrison rooms framing intersecting `4.8–5.4 m` L/T-shaped street alleys with perpendicular room-cutting doorways for classic street-corner ambushes.
4. **Central Citadel Cloister (`CP 2` Centerpiece — 3 Archetype Variants, clear of `r = 22 m` central plaza)**:
   - *Fortress Cloister* (`CanyonCitadel` / `MountainPass`): 4 corner walk-in bastion rooms + twin E/W covered cloister hallways + wide N/S arched approach gates (`14 m` clear).
   - *Reactor Vault* (`CalderaBasin`): High overhead split-canopy hangar frame (`6.4 m` clearance) + 4 radial covered breach vestibules pouring into the shadowed reactor bowl.
   - *Urban Courtyard* (`TwinRidges` / `Archipelago`): 4 offset corner garrison buildings framing an intersecting street-corner plaza with covered flank arcades.
5. **Base & Flank Garrison Compounds (`CP 0`, `CP 1`, `CP 3`, `CP 4`)**: Walk-in flanking bunkers & covered flank galleries placed symmetrically outside the `r = 15 m` capture plinth, all Landing Pads, and the `>= 22 m` central hover-tank thoroughfare.

---

## 4. Indoor-Capable AI Navigation (`NavGraph`)

- Every placed `BuildingInstance` emits semantic `NavNode`s at **doorway thresholds** (`outside <-> inside`), **room centers**, and **hallway baffle corners**, connected to CP anchors and outdoor corridor junctions (`<= 96` nodes total).
- At map generation (`< 0.1 ms`), 5 reverse Dijkstra sweeps precompute `next_hop_to_cp: [[u8; 5]; MAX_NAV_NODES]` (`480 B`).
- At runtime (`O(1)` per AI tick), AI infantry route naturally through doorways, covered flanking galleries, alley corners, and bastion rooms—falling back to 3-ray whisker steering when rounding indoor corners during CQC firefights.

---

## 5. Verification Gates

| Gate | Target |
|---|---|
| External crates | `0` |
| Unit & 100-Seed Fuzz Suite | Multi-building doorway passability, zero floating/overlapping structures, `>= 22 m` central tank lane preserved, zero projectile tunneling, roof air-strike shelter, grenade wall bounce, 3P camera spring-arm zero-clip, and AI indoor doorway traversal |
| Code quality | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` |
| Performance @ `1280×720` | `>= 400 FPS` (`--bench-frames 240`) |
| Binary Size | `< 600 KiB` (`614,400 B`, CI cap updated if exceeding `550 KiB`) |
| Visual QA | Multi-seed PNG inspection verifying indoor corridors, walk-in bunker firefights, crisp corners, interior shadows/lights, and zero clipping |
