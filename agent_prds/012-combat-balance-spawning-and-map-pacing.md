# PRD 012: Combat Balance, Tactical Cover, Safe Spawning & Map Pacing

## 1. Executive Summary & Root-Cause Diagnosis

Playtesting of **ORBITAL FRONT** after procedural seeded map generation (PRD 011) identified four core gameplay pacing and combat-feel gaps that hold the ground and orbital loops back from classic *Star Wars: Battlefront II* intensity:

1. **Oversized Ground Distances & Empty Mid-Lane Sprints**: `home_dist = 620–725 m` and `flank_u = 455–560 m` force `~55 s` empty jogs between bases, spreading 28 AI infantry thin across open terrain with long lulls between firefights.
2. **Sparse Corridor Cover & Oversized Box Colliders**: Mid-lane corridors lacked rhythmic leapfrog cover, several Command Post plazas lacked defensive perimeter barricades, and rotated barricades used inflated square AABBs (`4.4 m × 4.4 m` instead of orientation-matched `5.6 m × 1.25 m`).
3. **Unsafe Static Spawns & Missing Sustainment**: Fixed CP spawn offsets risked clipping into fortifications or dropping players/AI directly in front of enemy barrels; the Respawn screen defaulted to Home `CP0` even when forward CPs were held; expended ordnance could never be replenished on foot.
4. **Flat Class Differentiation & Uncalibrated Weapon/Subsystem Tuning**: All four infantry classes shared similar TTK profiles without headshot rewards, anti-armor multipliers, or distinct Capital Cruiser subsystem consequences, and AI troopers fired without line-of-sight awareness.

To deliver these cleanly without merge contention, PRD 012 executes in two sequential phases:
- **Phase 6A (PR #17 — `balance-designer`)**: Tightened base spacing & map scale, staggered corridor cover & perimeter barricades, orientation-accurate AABBs, fast ray-AABB + terrain-crest `has_line_of_sight`, enemy-aware `safe_spawn_point_for_cp`, `1.5 s` spawn protection, frontline-default respawn, and friendly CP resupply/field-heal aura.
- **Phase 6B (PR #18 — `weapons-ai-eng`)**: Class weapon overhaul, universal `1.4x` / Marksman `1.6x` headshots, `2.0x` anti-armor Heavy AT Rocket, Engineer 5-pellet Scatter Blaster & passive Starfighter auto-repair, `650–800 HP` Capital Cruiser Subsystems with gameplay consequences, and LOS-aware flanking AI.

---

## 2. Base Closeness & Map Pacing (`src/terrain_math.rs`)

### 2.1 Scale Compression & Travel-Time Targets

Infantry sprint speed is `~17.8 m/s` (Trooper `12.0 × 1.48`). Tightening the active theater from `~1450 m` end-to-end down to `~850 m` cuts dead transit time in half while preserving clear sightlines, flanking arcs, and hover-tank lanes:

| Parameter | Prior (PRD 011) | PRD 012 Target | Resulting On-Foot Pacing |
|---|---|---|---|
| `home_dist` (Home ↔ Center) | `620–725 m` | **`350–415 m`** | `~20–24 s` sprint; `~10–12 s` to mid-lane contact |
| `flank_u` (Flank lateral) | `455–560 m` | **`250–315 m`** | `~15–20 s` flank assault to Center (`258–339 m` diag) |
| `flank_v` (Flank forward offset) | `100–210 m` | **`65–125 m`** | Balanced staggered flank arcs |
| CP plateau `flat_radius` | `[72, 56, 68, 56, 72] m` | **`[56, 46, 54, 46, 56] m`** | Crisp, tightly framed capture plazas |
| Home Landing Pad offset & radius | `(±68, ∓56) m`, `r = 26 m` | **`(±58, ∓42) m`, `r = 24 m`** | `71.6 m` from CP center (`< 5 s` sprint to cockpit!) |
| Flank Landing Pad offset & radius | `(∓66, ∓48) m`, `r = 24 m` | **`(∓52, ∓38) m`, `r = 22 m`** | `64.4 m` from Flank CP (`< 4 s` sprint to cockpit!) |
| Main corridor `half_width` / `skirt` | `46 m` / `74 m` | **`36 m` / `52 m`** | Framed canyon walls with `>= 22 m` central tank road |
| Flank corridor `half_width` / `skirt` | `36 m` / `62 m` | **`28 m` / `44 m`** | Tight tactical ridge flanks |
| Outer mountain ring rise | `980–1480 m` | **`680–980 m`** | Dramatic peaks hug the `~850 m` theater |
| Planetary horizon dropoff start | `1900 m` | **`1350 m`** | Seamless blend to `PlanetSphere` at `5600 m` |
| Orbital Cruiser `orb_half_sep` | `590–740 m` | **`460–560 m`** | `920–1120 m` intense capital broadside duel |

### 2.2 Geometric & Fairness Invariants (All 5 Archetypes × 3 Symmetry Modes)
1. **180° Rotational Symmetry (Default)**: `|dist(CP0, CP2) - dist(CP4, CP2)| < 0.5 m`, `|dist(CP1, CP2) - dist(CP3, CP2)| < 0.5 m`, identical Home & Flank elevations.
2. **Clean Separation**: Minimum inter-CP distance `>= 200 m` across all 3 symmetry modes (`>= 255 m` in `Rotational180`), `Home -> Pad < 90 m`, and ZERO overlap between any Landing Pad (`r + 10 m`) and any sibling pad or non-owner CP plinth (`r = 15 m`).
3. **Walkable Corridors**: All 6 carved corridor centerlines maintain `terrain_normal.y >= 0.80` across every archetype.
4. **Hover-Tank Thoroughfare**: `tank_lanes` run within `|u| <= 9 m` of the main corridor centerlines, guaranteed clear inside a `>= 22 m` obstacle-free road.

---

## 3. Tactical Obstacles, Cover Network & Line-of-Sight (`src/world/mod.rs`)

### 3.1 Orientation-Accurate Collision AABBs
Every `StructureProp` AABB matches its rendered geometry and world rotation (`(s, c) = yaw.sin_cos()`, `(ca, sa) = (c.abs(), s.abs())`):
- **Bunker (`MeshId::Bunker`, `16 m × 12 m × 5.5 m`)**: horizontal half-extents `(ca * 7.6 + sa * 5.6, 2.8, sa * 7.6 + ca * 5.6)`.
- **Watchtower (`MeshId::Tower`, `8.4 m × 26 m`)**: `(4.2, 13.0, 4.2)`.
- **Barricade (`MeshId::Cube`, `5.6 m × 1.35 m × 1.25 m`)**: **`(ca * 2.8 + sa * 0.65, 0.7, sa * 2.8 + ca * 0.65)`** — eliminates fat invisible collision corners around angled waist/chest barricades.
- **Boulder (`MeshId::Asteroid`, `r = 3.6–7.6 m`)**: `(r * 0.78, r * 0.65, r * 0.78)`.

### 3.2 Rhythmic Cover Distribution & Clearance Guarantees
- **Main Assault Corridors (`CP0↔CP2`, `CP2↔CP4`)**: Staggered cover clusters at `t = 0.28, 0.50, 0.72` (every `~80–90 m`), alternating left/right shoulders at `±18–24 m` off centerline, plus flanking mid-lane bunkers at `t = 0.50, ±36 m`. Leaves `>= 26 m` clear central lane (`> 22 m` hover-tank requirement).
- **Flank Corridors (`CP0↔CP1`, `CP1↔CP2`, `CP4↔CP3`, `CP3↔CP2`)**: Staggered cover clusters at `t = 0.35, 0.65` (every `~80–95 m`) at `±16.5–21.5 m` off centerline, preserving `>= 26 m` central clearance.
- **Command Post Defensive Rings**: 4–6 angled chest-high barricades at `r = 19.5–22 m` around every Command Post (`CP0..CP4`), strictly outside the `r = 15 m` inner capture plinth so contesting a point rewards tactical peeking and flanking.
- **Natural Biome Boulder Outcrops**: `~34` biome-tinted rock outcrops placed across the active battlefield (`r <= 760 m`), strictly clear of corridor centerlines (`>= 14 m + r`), CP plateaus (`flat_radius + 10 m`), and Landing Pads (`pad.radius + 14 m`).

### 3.3 Fast Line-of-Sight Query (`World::has_line_of_sight`)
`World::has_line_of_sight(&self, a: Vec3, b: Vec3) -> bool`:
1. Tests slab `Aabb::ray_intersect(a, dir, dist)` against all `blocks_movement` structures with vertical span `>= 1.1 m` (Bunkers, Towers, Boulders, and chest-blocking Barricades; eye-height over-cover peeks above `y + 1.35 m` cleanly clear chest-high barricades!).
2. Samples 3 intermediate terrain crest checkpoints (`t = 0.25, 0.50, 0.75`) for ground-band rays (`y < 1400 m`), returning `false` whenever `terrain_height(x, z) > p.y + 0.35`.

---

## 4. Safe Action-Forward Spawning, Spawn Protection & CP Resupply

### 4.1 Enemy-Aware Obstacle-Free Spawning (`World::safe_spawn_point_for_cp`)
- Evaluates 8 angular candidates around `r = 16–30 m` biased along `preferred_dir` (two rings: outer `~22–27.5 m`, inner `~16–21.5 m`).
- Rejects candidates overlapping any `StructureProp` AABB (with `1.6 m` horizontal padding) or steep terrain (`normal.y < 0.84`).
- Scores valid points by `min_enemy_dist.min(120.0) + dir_dot * 18.0` — prioritizing distance from living enemy troopers and hover tanks whenever enemies threaten the CP, and favoring the frontline edge facing the fight when clear.
- Runs a final `resolve_structure_collision(pos, 1.2, 1.85)` + `ground_support_y` snap as an absolute guarantee against clipping.

### 4.2 Spawn Protection & Frontline Action Staging
- **`Trooper::spawn_invuln_timer`**:
  - Player respawns receive **`1.5 s`** invulnerability; AI infantry respawns receive **`1.2 s`**.
  - `Trooper::take_damage` ignores all damage while `spawn_invuln_timer > 0.0` (and suppresses false damage flash/indicators).
  - Firing primary or secondary weapons immediately zeroes `spawn_invuln_timer = 0.0` so spawn protection never grants free uncontested shots.
- **Frontline Default Respawn**: On death, `selected_spawn_cp` automatically defaults to the **friendly CP closest to `CP2` (frontline)** instead of always reverting to Home `CP0` (while still letting the player cycle to any friendly CP with `Left/Right/Tab`).
- **Action-Forward Match Start**: Player spawns on the clear forward-pad perimeter of `CP0` facing `CP2` (`~45–60 m` from Vanguard Pad Alpha, `< 4 s` to board a starfighter OR `~8 s` straight into live mid-lane combat), with initial AI squads staged tightly across the `~380 m` frontline so firefights erupt immediately.

### 4.3 Friendly Command Post Resupply & Field-Heal Aura
When a living infantry player stands on foot inside a friendly owned Command Post (`r <= 28 m`, `|dy| < 14 m`) or inside a friendly Capital Cruiser Hangar bay:
- **Field Heal**: Restores **`+10 HP/s`** up to `max_health`.
- **Ordnance Resupply**: Accumulates `Trooper::resupply_timer`; every **`6.0 s`**, restores **`+1`** secondary ammo up to class maximum (**`4`** across Trooper, Heavy, Marksman, Engineer).

---

## 5. Weapon, Class, Subsystem & AI Balance Matrix (Phase 6B Contract for `weapons-ai-eng`)

Phase 6B implements the following combat-balance contract directly on top of Phase 6A's tightened maps, cover network, and `World::has_line_of_sight`:

### 5.1 Infantry Class & Weapon Matrix

| Class | HP / Shield | Move Speed | Primary Weapon | Primary Profile | Secondary Ordnance (`Max 4`) | Passive / Class Trait |
|---|---|---|---|---|---|---|
| **Trooper** | `100 / 40` | `12.0 m/s` | DC-15 Balanced Rifle | `26 dmg`, `0.135 s` CD, `265 m/s`, tight mid-range bloom | **Thermal Frag** (`115 dmg`, `10.5 m` splash, `4.5 s` CD) | Versatile all-rounder; `1.4x` headshot |
| **Heavy** | `150 / 65` | `10.0 m/s` | Rotary Repeating Cannon | `19 dmg`, `0.085 s` CD, `240 m/s`, sustained suppression | **AV Rocket** (`165 dmg` base, **`2.0x` anti-armor = `330 dmg`** vs Hover Tanks & Turrets, `11 m` splash, `5.5 s` CD) | High suppression + dedicated anti-armor role; `1.4x` headshot |
| **Marksman** | `85 / 35` | `12.8 m/s` | Longshot Pulse Beam | `72 dmg`, `0.52 s` CD, `480 m/s`, razor-zero spread | **Recon Overcharge** (`130 dmg` piercing shot + instant shield & heat reset, `5.0 s` CD) | **`1.6x` precision headshot** (`115.2 dmg` crit — rewards skill!) |
| **Engineer** | `105 / 55` | `12.4 m/s` | CQB Scatter Blaster | **5-pellet burst** (`16 dmg × 5 = 80 max` close range, `±0.055` spread cone, `0.42 s` CD) | **Repair Burst** (`+110` vehicle repair within `32 m`, `+50 HP` + full shield ally aura within `20 m`, `3.5 s` CD) | **Passive Starfighter Auto-Repair** (`+8 HP/s` hull & `+6/s` shield while piloting!) |

### 5.2 Universal Headshot Detection (`src/sim/combat.rs`)
- Evaluate upper head sphere (`t.position + (0, 1.58, 0)`, `r = 0.42 m`) before chest sphere (`t.position + (0, 1.05, 0)`, `r = 1.05 m`) on direct infantry projectile hits (`splash_radius == 0.0`).
- Apply **`1.6x`** multiplier for `ProjectileKind::SniperBolt` and **`1.4x`** for all other direct infantry bolts; award distinct `+25 HEADSHOT` bonus feedback / crisp hit-confirm cue!

### 5.3 Capital Cruiser Subsystem Balance & Gameplay Impacts (`src/world/entities.rs`, `src/ai/mod.rs`, `src/sim/combat.rs`)
Tightened orbital spacing (`920–1120 m`) means fighters reach enemy cruisers faster; subsystems are hardened to **`650–800 HP`** so each kill feels earned and shifts the battle meaningfully:

| Subsystem | HP | Gameplay Impact When Destroyed | Ticket Penalty |
|---|---|---|---|
| **Shield Generator** (`0`) | **`700 HP`** | Permanently drops cruiser shields to `0` & halts shield regen; exposes hull & remaining subsystems | `-25` |
| **Bridge** (`1`) | **`800 HP`** | Degrades cruiser turbolaser & flak targeting accuracy (`2.4x` spread) and slows enemy AI reinforcement coordination | `-25` |
| **Engines** (`2`) | **`720 HP`** | Increases enemy AI starfighter respawn delay by `+4.0 s` and weakens cruiser defensive readiness | `-25` |
| **Turrets** (`3`) | **`650 HP`** | Cuts broadside volley from `3` -> `1` slow bolt (`2.6–3.8 s` CD) and disables anti-starfighter flak battery | `-25` |
| *All 4 Destroyed* | — | Cruiser crippled (`hull -> 0`), colossal explosion | `-40` bonus |

### 5.4 LOS-Aware Flanking AI (`src/ai/mod.rs`)
- Before firing, AI infantry check `world.has_line_of_sight(muzzle, enemy_aim)`.
- If sightline is obstructed by a bunker, boulder, barricade, or ridge crest, AI withholds wasted fire and transitions into a lateral flanking vector (`TakeCoverStrafe` / flank step around the obstacle) until LOS clears.
- AI prioritizes contested CPs, uses class-appropriate engagement bands (Engineer rushes `18–26 m` for Scatter Blaster CQB; Heavy holds `35–55 m` firing lanes; Marksman holds `70–130 m` overwatch; Trooper flexes `28–55 m`).

---

## 6. Verification Gates

| Gate | Target |
|---|---|
| External Crates / `flt2dec` | `0` external crates; zero `core::num::flt2dec` |
| Stripped Release Binary Size | `< 550 KiB` (`563,200 B`, aiming `<= 525 KiB`) |
| Static Hygiene | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` |
| Map Pacing Unit Tests | All 5 archetypes & 3 symmetry modes: `Home->Center 340..430 m`, `Flank->Center 240..340 m`, `Home->Pad < 90 m`, zero pad overlaps, walkable corridors `normal.y >= 0.80` |
| Cover, LOS & Spawn Tests | Zero initial unit or `safe_spawn_point_for_cp` AABB overlaps across 10 seeds; `has_line_of_sight` blocked by bunker & clear in open; spawn protection blocks damage until expiry or firing; friendly CP resupply heals & restores ammo |
| Visual Capture Verification | `--capture-dir` 7-shot tour visually inspected at high resolution (`01`, `02`, `03`, `05`) with zero clipping and crisp composition |
