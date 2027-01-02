# PRD 069 — Procedural Galactic Campaign Mode (Frontier Adventure)

## 1. Objective & Vision

Add a single-player **Galactic Campaign Mode** to ORBITAL FRONT built around an **adventurer-first roaming fantasy**: you pilot your own ship freely across a **procedurally generated `N`-planet 3D star sector**, cruising past ringed worlds, asteroid belts, nebula lanes, and pulsing distress flashpoints, diving straight into continuous space-to-ground Conquest battles across **skyline cities, frontier worlds, and citadel fortresses**, earning War Credits (`CR`) and permanent gear unlocks as you carve a path across the galaxy.

### Key Design Pillars
- **Roaming Adventurer First, Zero Spreadsheet Friction:** No rigid boardgame move locks, no forced skip-turn drydock lockouts, and no 4X micromanagement. After every battle you launch right back into your cockpit outside the planet you just fought over — point your nose at any world on the horizon, hit boost through slipstream lanes (or `[M]` quick-jump anytime), and dive straight into the next fight.
- **Every Galaxy Is Seeded & Alive:** `generate_galaxy(seed, size_class)` builds `5..=18` worlds (`MAX_PLANETS = 24`) across 4 distinct 3D star-sector topologies with guaranteed biome variety, collision-free sci-fi naming, unique silhouettes (size, tilt, rings, asteroid belts, `Day`/`Dusk`/`Night` mood), and pulsing frontier flashpoint beacons (`SKYLINE SIEGE`, `DISTRESS RAID`, `ORBITAL BLOCKADE`, `CITADEL ASSAULT`, `UNCLAIMED FRONTIER`).
- **Planets vs. Cities Feel Distinct:** Each planet hosts `1–2` surface sites (`Mixed` City with lit perimeter skyscrapers + urban plazas/neon gates, `Outdoor` combined-arms frontier, or `Indoor` citadel fortress). **`Indoor` is hard-capped at `<= 25%`** of total sites; both faction homeworld finales are **`Large Mixed` skyline + orbital sieges**.
- **Client-Side SP Only, Zero New Crates:** `server/` and `src/net/protocol.rs` remain untouched; zero `serde`, zero `flt2dec`, zero new `512×512` textures.

---

## 2. Binary Size & Performance Budgets

Verified `v0.4.0` baseline (`HEAD` `627eaef`):
- macOS `target/release/orbital-front`: **`1,115,088 B` (`1,088.95 KiB`)** vs. current CI/Release cap `1,179,648 B` (`1,152 KiB`)
- WASM `orbital_front_web.wasm` (`+simd128`): **`1,078,756 B` (`1,053.47 KiB`)** raw / **`425,566 B` (`415.59 KiB`)** gzipped (`dist-web/` total `455.56 KiB` gz)
- Android `orbital-front-android-arm64.apk`: **`1,551,744 B` (`1.48 MiB`)**

### Updated CI & Release Cap + Targets
- **Raise BOTH `.github/workflows/ci.yml:73` AND `.github/workflows/release.yml:37`** macOS release binary cap from `1,179,648 B` (`1,152 KiB`) → **`1,572,864 B` (`1,536 KiB` / `1.5 MiB`)**, giving **`~447 KiB` headroom** while still catching accidental bloat or dependency drift.
- **WASM impact target:** `<= +110 KiB` raw / `<= +35 KiB` gzipped; `0 ms` added texture bake time.
- **3D Hub runtime budget at `N = MAX_PLANETS (24)`:**
  - `~280–360` render instances, `~10–14` draw calls (well inside `4096` initial instance buffer).
  - Attach `PointLight`s only to the nearest `4–6` planets + flagships/star (`<= 20` total, inside `MAX_POINT_LIGHTS = 32` at `src/render/frame_pack.rs:33`).
  - Full name/dispatch cards only for hovered/approached/nearest `1–2` planets; diamond pips for distant worlds (`< 400` HUD quads).
  - Entire sector bounded to **`r <= 3,200 m`** (`6.4 km` diameter vs. `WEBGL_FAR_PLANE = 45,000.0` at `src/render/frame_pack.rs:34`).
  - Pure galaxy generation `< 0.2 ms`; `5` hub planet meshes `< 1 ms`.

---

## 3. Procedural Galaxy Generation (`src/campaign/galaxy.rs`)

### 3.1 Capacity & Sector Size Classes
```rust
pub const MAX_PLANETS: usize = 24;
pub const MAX_LANES: usize = 48;
pub const MAX_SITES_PER_PLANET: usize = 2;
pub const GALAXY_VER: u32 = 1;
```
Mirror `MapSize::default_cp_range()` with a `SectorSize` selector on the Campaign Entry screen (plus a rerollable `u64` `GALAXY SEED`):

| `SectorSize` | Planet Count `N` | Min Homeworld Hops (BFS) | Starting `CR` | Passive `CR/battle` Cap | AI Raid Cooldown | Mid-Game AI Pulse | Target Length |
|---|---|---:|---:|---:|---:|---|---|
| `Small` | `5–7` | `>= 3` | `350` | `280` | `1` battle | None | `~30–45 min` (`5–7` battles) |
| `Medium` *(default)* | `8–12` | `>= 4` | `250` | `360` | `1` battle | None | `~60–90 min` (`7–11` battles) |
| `Large` | `13–18` | `>= 5` | `250` | `440` | `2` battles | Every 4 battles, fortify 1 AI Frontier world (`EntrenchedWar`) | `~90–140 min` (`10–16` battles) |

### 3.2 4 Seed-Rolled 3D Sector Topologies (`r <= 3,200 m`, `min_planet_gap >= 720 m`)
1. **Twin-Arm Spiral:** Two logarithmic spiral arms orbiting a central star/nebula asteroid core; Homeworlds near opposite outer tips (`±2,600 m`).
2. **Ring Nebula:** Tilted orbital ring (`r = 1,800..2,800 m`) with `1–2` inner hub worlds inside an `Asteroid` debris halo.
3. **Archipelago Cluster:** `3–4` planet clusters linked by asteroid-choked slipstream lanes.
4. **Spine Corridor:** Elongated ridge (`±3,000 m` X, `±950 m` Z/Y) with alternating `±320 m` vertical offsets for dramatic downrange silhouettes.

### 3.3 Free-Roam Slipstream Lanes & Tier Assignment
1. **Homeworld Placement:** Pick the **diameter pair** (maximum Euclidean separation in 3D hub space) as Vanguard / Dominion Homeworlds.
2. **Slipstream Network + Flanks:** Build a **Prim MST** (`degree <= 4` per planet) and add **`floor(N / 3)`** short non-duplicate cross-edges so every chokepoint has a flanking route. Store adjacency in `adj_mask: u32` per `PlanetNode` and precompute `lanes: [(u8, u8); MAX_LANES]`.
   - **Adventurer Flight Rule:** You can **freely fly anywhere** in the 3D sector (zero invisible walls!). Flying along glowing slipstream lanes gives a **2.2× cruise boost** so jetting across the galaxy feels thrilling and fast (`6–12 s` between worlds).
   - **Frontier Assault Rule:** Any `Neutral` world, any enemy world connected to friendly territory (or within 1 hop of the front), or any pulsing Flashpoint is immediately drop-ready; the Enemy Homeworld unlocks once at least one adjacent system is held (or `>= 50%` of the sector is friendly) so the finale feels earned without ever trapping you in one linear corridor.
3. **Hop Guard:** Enforce BFS shortest path between Homeworlds `>= min_hops`; deterministically re-salt up to `16` attempts if violated.
4. **Tier Assignment:**
   - `Homeworld` (`2`): diameter endpoints.
   - `Industrial / Core` (`round(N * 0.25)`, clamped **`1..=5`** — guarantees `>= 1` Core world even on `N = 5` `Small` sectors so total sites `S >= 8`!): highest-degree internal hub nodes.
   - `Frontier` (remaining): outer / lower-degree worlds.
5. **Starting Ownership (3-State: `Neutral` / `Vanguard` / `Dominion`):** Each faction starts holding its Homeworld + `floor(N / 6)` nearest adjacent Frontier worlds (`Small: 1`, `Medium: 1–2`, `Large: 2`); middle worlds start **`Neutral`** (`FrontierScramble`, zero 3rd-party AI empire).

### 3.4 Planet/Site Ratios, Naming & Visual Signature
- **Sites per Planet (`1–2` surface sites, zero standalone pure-space nodes):**
  - `Homeworld`: always `2` (`S1: Indoor / Medium` citadel breach → `S2: Mixed / Large` skyline + orbital finale).
  - `Industrial / Core`: `2` sites (`Mixed` + `Mixed` or `Indoor`).
  - `Frontier`: `1` site (`Mixed` or `Outdoor`).
- **Hard Site Ratios (out of total sites `S >= 8`):**
  - **`Indoor`:** hard-capped at `floor(S * 0.25)` (`>= 2` = Homeworld S1s; guaranteed `<= 25.0%` because `core >= 1` ensures `S >= 8`).
  - **`Outdoor`:** `15–25%` of total sites.
  - **`Mixed` City:** remaining `50–60%`.
- **Deck-Deal Guarantees:**
  - **Biomes:** Round-robin deal all 5 `BiomeId`s before repeating — even a 5-planet `Small` sector visits all 5 biomes.
  - **Perks** (`Shipyard > Munitions > Refinery > SpecOpsAcademy > SensorRelay`):
    - `Small`: guarantees `Shipyard` + `Munitions` + 3rd core perk.
    - `Medium`: guarantees `>= 1` of all 5 perks.
    - `Large`: guarantees `2` `Shipyard`s (one per sector half) + `>= 1` of every other perk.
- **Deterministic Naming & Dispatches (zero heap alloc, zero duplicates):**
  - Planets combine `SECTOR_PREFIXES` (`src/terrain_math.rs:915`) style with a compact **`24` root × `16` epithet** table; resolve collisions via deterministic probe (Roman `II–IX` fallback).
  - Cities use a **`12` prefix × `12` suffix** table keyed to theater role (`Mixed` city vs. `Outdoor` outpost vs. `Indoor` citadel/reactor).
  - Live 1-line **Frontier Dispatch** tag per world (`UNCLAIMED FRONTIER`, `SKYLINE SIEGE`, `DISTRESS RAID`, `ORBITAL BLOCKADE`, `CITADEL ASSAULT`, `FRIENDLY PORT`) derived purely from ownership/tier/flashpoint state.
- **Per-Planet Hub Silhouette Signature** (prevents clones across `12–18+` worlds):
  - `radius_m`: `95..210 m` (Homeworlds `185..210 m`, Frontier `95..135 m`).
  - `axial_tilt_rad`: `±0.38 rad` (`±22°`) + deterministic spin phase.
  - `has_ring`: `~30%` of planets (dust vs. cryo ring strip aligned to tilt).
  - `asteroid_belt_count`: `0..18` orbiting `MeshId::Asteroid` rocks.
  - `tint_jitter`: `±12%` per-instance `inst_color` multiplier + `LightingMood` (`Day` / `Dusk` / `Night`).

---

## 4. Adventurer Loop, Economy & Rules (`src/campaign/rules.rs`)

### 4.1 Seamless Roaming Loop (Zero Forced Dead Time)
1. Launch right into your starfighter outside your flagship (`VCS RESOLUTE` / `IDS SOVEREIGN`) in the 3D Sector Hub.
2. **Roam freely:** Fly directly toward any planet on the horizon (catching slipstream lane boosts for `2.2×` speed), cruise through its glowing orbital entry ring (`< 450 m`) or tap/click its pin (or hit `[M]` for the instant 2D tactical quick-jump + loadout/repair bay).
3. **Dive into battle:** Pick a surface site (or hit `DROP IN` directly on single-site worlds) → `1.3 s` warp-dive flash + thruster audio/haptic surge → continuous space-to-ground Conquest battle!
4. **Collect bounty & keep moving:** Post-battle 1-panel debrief shows `CR` earned, planet flip, flagship battle-scar delta, any new enemy flashpoint on the frontier, and `AUTO-SAVED` → **1 tap/click launches you straight back into orbit around that world**, ready to fly to the next fight!
5. **World only reacts between battles** (never steals a planet out from under you while you're admiring a nebula or sightseeing in the hub!).

### 4.2 Win, Loss, Retreat & Frontier Flashpoints
- **Win:** Capture both sites of the Enemy Homeworld **OR** liberate **`>= 75%` of all worlds** (no tedious endgame mop-up on `Large` galaxies). Victory screen displays run stats, `galaxy_seed`, and `NEW GALAXY`.
- **Loss:** Lose your Homeworld with **`0` other worlds held** (*Veteran*: lose your Homeworld at all).
- **Normal Battle Defeat / Mid-Battle Retreat:** Your flagship breaks orbit back to the nearest friendly world; the contested site remains enemy-held; you still earn salvage `CR`, enemy cruiser damage persists if you re-attack right away, and you fly straight back out!
- **Flagship Battle Scars (Zero Forced Skip-Turn Lockout!):**
  - If your flagship is crippled (`hull == 0`), it **never ends the run and never forces a boring skipped turn** — emergency crews immediately weld it back to the **`50%` hull / max `2` subs offline** floor before your next drop, while the enemy gets 1 opportunistic frontier raid pulse (`defense_node` flashes as a `DISTRESS RAID`!). You can fly right into battle with visible battle scars (red-alert Bridge / `6°` Engine list) OR swing by a friendly port / `[M]` repair bay to spend `CR` and patch back to 100%!
- **Operational Momentum:** Capturing Site 1 of a 2-site planet shifts Site 2 from `EntrenchedWar` to `FrontierScramble`/`OffsetSkirmish` and cuts defender starting tickets by `-20%`.
- **Pulsing Frontier Flashpoints:** Max `1` active enemy raid (`defense_node`) at a time, visibly pulsing with an amber distress flare in the 3D hub! Fly over to **Defend** (`EntrenchedWar` + `+25` defender tickets + bonus bounty, granting a `1`-battle immunity cooldown `defense_immune_node` to prevent ping-pong loops) — or ignore it and push deeper elsewhere (the undefended outpost falls after your next battle).

### 4.3 Planet Perks (Wired to Existing Sim Knobs)
- **Shipyard:** Auto-repairs `+25%` flagship hull + `1` offline subsystem after every battle.
- **Munitions Depot:** `+15%` starting tickets on adjacent battles.
- **Refinery:** `+80 CR` passive supply per battle (subject to `SectorSize` cap).
- **Special Ops Academy:** Starts battles with `unlocked_jet = true` (bypassing `400 PTS`).
- **Sensor Relay:** Highlights the enemy's next planned raid target on the 3D hub & `[M]` map + `+1` starting CP bias.

### 4.4 Capped Flagship Damage Carryover (Drama Without Death Spirals)
Persist `(hull_frac, offline_sub_mask)` for **both** flagships across battles (`[ShieldGenerator, Bridge, Engines, Turrets]`). Before every battle, apply a free crew field-patch floor:
- **`hull_frac >= 0.50`** (`50%` minimum entering hull).
- **Max `2` subsystems offline simultaneously** (automatically patching `Engines` and `Turrets` first so ship weapons stay playable while keeping `Bridge` red-alert / `ShieldGenerator` outage visible).
- **Clear Status Warnings:** Whenever carrying battle scars, both the Hub Inspect card and Deploy banner render crisp amber/red pills (`BRIDGE OFFLINE // +40% SPREAD`, `ENGINES OFFLINE // 6 DEG LIST`, `SHIELDS OFFLINE`).
- **AI Parity:** Crippled enemy flagship skips `1` offensive raid and returns at `>= 50%` hull / max `2` subs offline.

### 4.5 War Credits (`CR`) & Adventurer Progression
- **Income:**
  - Supply payout per battle: `Capital 120`, `Industrial 90`, `Frontier 60`, `Refinery +80` (capped by `SectorSize`: `280` / `360` / `440 CR`).
  - Combat bounty: `min(player_score / 4, 220) CR` • World capture bonus: `+100 CR` • Enemy flagship cripple: `+120 CR` • Distress defense bonus: `+75 CR`.
  - Defeat/retreat salvage: `max(player_score / 6, 100) CR` (and enemy subsystem damage persists if you re-drop next!).
- **Sinks (flat prices, quick 1-tap buys in Hub / `[M]` Bay):**
  - Subsystem repair: `75 CR` • Hull `+35%`: `100 CR`.
  - Permanent `Jet` license: `350 CR` • Permanent faction elite (`Aegis`/`Infiltrator`) license: `600 CR`.
  - Permanent **`MK II` Veterancy Floor** (`250` mastery pts per class): `250 CR/class` (**`MK III ELITE` at `600` pts remains a live in-battle earn** per PRD 033).
  - Loadout carryover: `selected_weapon_variant: [WeaponVariant; 6]` persists automatically (free).
  - Single-battle Fleet Orders: *Reinforcements* (`+30` player tkts, `150 CR`), *Orbital Barrage* (`-25` enemy tkts, `175 CR`), *Covert Sabotage* (enemy `ShieldGen` starts offline, `200 CR`).
- **Progress-Normalized AI Escalation** (`p = player_planets / N`):
  - `tier 0` (`p < 0.25`) · `tier 1` (`0.25..0.45`) · `tier 2` (`0.45..0.65`) · `tier 3` (`p >= 0.65` or Homeworld siege) — scaling bonus AI toward `MAX_BONUS_AI_PER_SIDE = 3` (`src/world/factions.rs:9`), `PrimaryB` mix, and `+15%` Core World defender tickets.
- **Difficulty Presets:**
  - *Recruit:* AI `-20` tkts, `0.75×` repair cost, `+150` start `CR`.
  - *Standard* *(default)*: baseline math above.
  - *Veteran:* AI `+25` tkts, faster AI escalation, lose Homeworld = instant campaign defeat.

---

## 5. Visuals, 3D Hub Flight, Warp Dive & City Upgrades

### 5.1 3D Sector Flight Hub (`src/campaign/hub.rs`)
- **Dedicated lightweight hub state** emitting directly into `SceneSnapshot` — does **not** instantiate `World`, `AiController`, terrain colliders, foliage, or grass chunks.
- **5 Vertex-Colored Biome Planets (`MeshId::COUNT: 44 → 49`):**
  - Add `MeshId::HubPlanetVerdant..HubPlanetDuskSalt` (`44..=48`).
  - **Required mirror updates:** add `44..=48` to **`OPAQUE_DRAW_ORDER`** (`src/render/frame_pack.rs:195`), **`MESH_BACKFACE_CULLABLE_MASK`** (`src/render/frame_pack.rs:251`), AND **`CULL_MASK_HI`** in **`web/webgl2.js:84`**!
  - Single shared `build_hub_planet(biome: BiomeId)` generator (`32×18` UV sphere = `594` verts / `1,152` tris each, `did == 0`, `~2–3 KiB` total, watertight CCW passing `audit_closed_solid_meshes_watertight_ccw_winding`).
  - Dual translucent additive `MeshId::ShieldDome` atmosphere halo (`1.06×` radius) tinted per world; orbiting `CapitalCruiserHull` fleet tokens (`~60–90 m`); `Asteroid` belts; glowing slipstream `Cylinder` lane beams; pulsing amber distress flares on active `defense_node` flashpoints; and a crisp player starfighter mesh flying forward in chase-cam view!
- **Diegetic Planet vs. City Readability:**
  - Equatorial ownership ring + faction-colored orbiting cruiser token = who holds orbit.
  - `1–2` scaled `MeshId::CommandPostBeacon` surface pins anchored to the sunlit hemisphere + a glowing orbital **Drop Ring** when approaching within `~600 m`, projecting clean clickable/tappable 2D `HUD_MODE_DIAMOND` site cards (name, `CITY` / `OUTPOST` / `CITADEL`, dispatch tag, perk, and battle-scar warnings).

### 5.2 Hyperspace / Warp-Dive Transition (`1.3 s`, Zero New Post-Process Passes)
`fs_composite` `fx_params.z` (`speed_factor`) only draws streaks outside `r = 0.68`, leaving the center transparent. Pair it with a **fullscreen `HudQuad` cyan-white flash (`0xD9F4_FFFF`)** to cleanly mask `Simulation::rebuild_map` and GPU mesh hot-swap (`Terrain` / `PlanetSphere`), accompanied by existing thruster/board audio cues and PRD 062 `AfterburnerPulse` / `VehicleBoard` haptics:
1. `0.00–0.45 s`: Ramp `camera_fov_deg` (`70° → 106°`), `fx_params.z` (`0 → 1.0`), and fullscreen `HudQuad` alpha (`0 → 1.0`).
2. `0.45–0.75 s`: **Hold `HudQuad` alpha = `1.0` (100% opaque center)** and run `rebuild_map` + GPU mesh hot-swap.
3. `0.75–1.30 s`: Fade `HudQuad` alpha (`1.0 → 0.0`), settle `fx_params.z` (`1.0 → 0.0`), `fov` (`106° → 70°`), and pulse `fx_params.x` (`reentry_intensity`) `0.6 → 0.0` during orbital descent.

### 5.3 City Skyline Upgrade & Dedicated `did == 17` Skyscraper Windows (`city_skyline == true` `Mixed` Maps Only)
Leave `Outdoor`, `Indoor`, and default standalone skirmish untouched unless `city_skyline == true`.
- **MapSize-Safe Perimeter Skyline Ring:** Derived from `src/terrain_math.rs:2090` (`ring_in0`, `ring_in1`) and `landing_pads`:
  - `max_obj_r = max(dist(cp) + cp.flat_radius + 24, dist(pad) + pad.radius + 32)`
  - `skyline_r_min = max_obj_r.max(ring_in0 * 0.72)` · `skyline_r_max = ring_in1 * 0.88`
  - Concrete bands: `Small` `~227–453 m` · `Medium` `~302–581 m` · `Large` `~418–784 m`.
  - Reject any tower intersecting landing pad takeoff lanes (`along in -10..110 m, |lat| < 30 m`), `corridors`, or steep slopes (`normal.y < 0.82`); sink base `-24.0 m` so zero towers float.
  - Store all `18–32` stepped monoliths in a **dedicated `city_skyline: Vec<RenderInstance>`** (non-nav, non-colliding for infantry/tanks) — **zero slots stolen** from `MAX_ARCH_VISUALS = 1850` (`src/world/architecture.rs:15`) or `MAX_NAV_NODES = 512` (`src/world/architecture.rs:13`).
- **2 Ground-Level Urban Cues:**
  1. **Stepped Street Facades & Neon Canopy Gates:** Around city CP rims (`r = 28–42 m`, clear of outpost doors & tank lanes), place vertical pilasters, emissive `Cube` signage bars (`material = [0.0, 0.9, 2.5, 3.0]`), and `LampPost` pairs inside `MAX_DRESSING_VISUALS = 960` (`src/world/dressing.rs:18`), capping city lights to `<= 24` inside `MAX_POINT_LIGHTS = 32`.
  2. **Paved City Plaza & Boulevard Aprons:** Expand `terrain_biome_weights` concrete weight (`uv.x = 1.0`) across CP plazas (`cp.flat_radius * 0.95`) and corridor roadways (`c.half_width * 0.75`) with `JerseyBarrier` medians + `LampPost` rhythms.
- **Dedicated `did == 17` World-Space Skyscraper Shader (Zero Impact on Capital Cruisers or Armor/Ships!):**
  - **Do NOT alter `did == 4`** (Capital Cruiser hull shader using local `lp`) or **`did == 15`** (troopers/tanks/starfighters armor shader `did==2||did==15`)!
  - Instead, claim the currently unused **`did == 17`** (cleanly outside `is_g` `15.5..16.5`) in **only** `src/render/shaders.rs` (Metal MSL) and `src/render/glsl_es3.rs` (single-source GLSL ES 3.00 for Android + WebGL2) — sampling **world space `wp`** (`wp.xz`, `wp.y`) so stretched `MeshId::Cube` skyline monoliths tile crisp warm-gold/cyan lit office window grids and dark metallic mullions vertically at `0` extra vertices/draw calls while leaving Capital Cruisers and armor/ships 100% untouched!
- **`LightingMood` (`Day` / `Dusk` / `Night`):** Sun elevation & sky scalar on `MapSpec::generate` (enforcing a readable ambient floor on `Night` worlds).

---

## 6. Architecture, Touchpoints & Input-Aware UI

### 6.1 `src/campaign/` Module Layout
- `src/campaign/mod.rs` — `CampaignState`, `SectorSize`, `CampaignDiff`, `WarpState`, `persist_enabled` flag, `dirty` flag.
- `src/campaign/galaxy.rs` — `generate_galaxy(seed, size_class)`, `PlanetNode`, `SiteNode`, `MAX_PLANETS = 24`, `MAX_LANES = 48`, naming tables, 4 topologies, MST + flanks + BFS guard.
- `src/campaign/rules.rs` — pure, unit-testable post-battle progression, AI frontier raid logic, battle payout, damage-cap field patch, repairs, licenses, Fleet Orders, win/loss detection.
- `src/campaign/hub.rs` — lightweight 3D Sector Hub free-roam flight (arcade auto-bank on yaw, slipstream lane boost, touch autopilot-cruise + drag-orbit), pin projection, and `SceneSnapshot` builder.
- `src/campaign/save.rs` — `V1` pure-ASCII serializer/parser (`[u8; 1024]` stack buffer, hex `u64`/`u32` helpers, corruption fallback).

### 6.2 Minimal Touchpoints in Reorganized `v0.4.0` Tree
- `src/lib.rs`: `pub mod campaign;`
- `src/types/mod.rs`: add `GamePhase::Campaign`
- `src/types/hud_state.rs`: add `Option<CampaignHud>` (or compact `CampaignHud` sub-struct) on `HudState`
- `src/types/ui_layout.rs`: add `TitleButton::Campaign` to `TitleLayout` (`src/types/ui_layout.rs:518`) at **`UiRect::new(vw - 224.0, 94.0, 208.0, 36.0)`** (symmetric with `controls_btn`, clears `y = 140` vista, `map_grid`, Android `PERF` pill, and Web `#util-bar` at `800×600`, `1280×720`, and `2400×1080`). Label: `CAMPAIGN` (no save) or `CONTINUE` (valid save); clicking opens inline Campaign Entry (`CONTINUE` / `NEW GALAXY` with overwrite confirm / `SECTOR SIZE` / `SEED` / `DIFFICULTY` / `BACK`).
- `src/sim/mod.rs`:
  - Add `pub campaign: CampaignState` to `Simulation`.
  - Hoist & restore `self.campaign` (including `persist_enabled`!) via `core::mem::take` across `*self = Self::new_with_overrides(...)` inside `rebuild_map` (`src/sim/mod.rs:604`) so battle transitions never wipe campaign state or save hooks.
  - Dispatch `GamePhase::Campaign` in `step()` and skip battle combat/radar/capture updates.
  - On `Victory | Defeat` when `campaign.active`: show compact 1-panel bounty & capture debrief + `LAUNCH TO ORBIT` returning directly to your cockpit outside that planet.
  - On `Paused` mid-battle when `campaign.active`: replace standalone `MAIN MENU` with **`RETREAT TO ORBIT`** (breaks off to nearest friendly world with salvage `CR` + auto-save) and **`SAVE & TITLE`** (exits cleanly to Title without erasing campaign progress).
- `src/sim/menus.rs` / `src/sim/scene_emit.rs` / `src/sim/hud_sync.rs`: thin `Campaign` handlers (Title click, hub `SceneSnapshot` emission, `CampaignHud` sync, `UiSelect`/`AfterburnerPulse`/`CpCapture` haptic triggers).
- `src/render/hud/mod.rs:45`: exclude `GamePhase::Campaign` from `tactical::draw_top_conquest_bar`, route `GamePhase::Campaign` to `menus::draw_campaign_overlay` (respecting PRD 064 `mode_str(hud, touch, gp, kbm)` — **zero keyboard clutter on mobile touch!**), and emit the fullscreen warp `HudQuad` when `warp.alpha > 0.0`.
- `src/main.rs`, `src/web.rs`, `src/android.rs`: skip `grass_field.update(...)` during `GamePhase::Campaign`; wire platform save/load hooks (Section 7).
- `src/controls.rs`: make ASCII `push_u32_ascii` / `push_bytes` helpers `pub(crate)` for reuse in `save.rs`.

### 6.3 Adventurer Hub Controls & PRD 064 Compliance (Desktop, Controller & Mobile Touch!)
- **Unlocked cursor by default** inside `GamePhase::Campaign` (zero mandatory pointer lock across macOS, Web, and Android; combat touch HUD stays hidden so the 3D starfield stays wide open!).
- **Quick-Jump Key:** Standardized on **`[M]`** everywhere (never `[TAB]`).
- **No `Q/E` roll collision:** Hub uses **arcade auto-banking on `A/D` yaw** so **`[E]` / `[Enter]` / tap pin** is unambiguously **Drop / Inspect**.
- **Three-Mode Input Table:**
  - *Touch-only (`is_touch_only()`):* **Drag empty space** to steer/orbit your starfighter camera smoothly across the 3D sector; **tap any distant planet pin** to engage **`3–5 s` cinematic autopilot cruise** (banking through slipstream lanes straight to that world — tap again on arrival to inspect or `DROP IN`!); plus clean corner HUD buttons **`MAP`** (2D tactical quick-jump + upgrade/repair bay) and **`DROP IN`** (appears automatically when near a drop-ready world). Zero `[M]`/`[E]`/`WASD` prefixes!
  - *Gamepad (`using_gamepad`):* Left stick free-fly steer, `RT/LT` boost/brake, `[A]` drop/inspect, `[X]` 2D map/bay, `[B]` back.
  - *Desktop KBM:* `W/S` thrust/brake, `Shift` boost, `A/D` yaw (auto-bank), drag to steer/orbit, click beacon to cruise/inspect, `[E]`/`[Enter]` drop/inspect, `[M]` toggle 2D map & repair/upgrade bay.

### 6.4 Exact `cruiser_ops` Spawn-Patch Contract
`CapitalShip::new` spawns full HP; after `World::from_map` on campaign battle launch, apply:
```rust
fn apply_campaign_flagship_state(ship: &mut CapitalShip, hull_frac: f32, offline_mask: u8) {
    debug_assert!(offline_mask.count_ones() <= 2);
    ship.hull = ship.max_hull * hull_frac.clamp(0.50, 1.0);
    ship.destroyed_notified = false;
    let mut alive_mask = 0u8;
    for (i, sub) in ship.subsystems.iter_mut().enumerate() {
        if (offline_mask & (1 << i)) != 0 {
            sub.hp = 0.0;
            sub.destroyed = true;
        } else {
            alive_mask |= 1 << i;
        }
    }
    ship.prev_sub_alive_mask = alive_mask; // prevents frame-1 lost_mask alerts/explosions
    if (offline_mask & 1) != 0 {
        ship.shield = 0.0;
    }
}
```
Required because `src/sim/cruiser_ops.rs:333` computes `lost_mask = ship.prev_sub_alive_mask & !cur_mask` and `src/sim/cruiser_ops.rs:412` gates the one-shot `-45` ticket shock on `apply_match_shock && ship.hull <= 0.0 && !ship.destroyed_notified`.

---

## 7. Zero-Crate Persistence (`src/campaign/save.rs`)

Because `parse_u32_ascii` (`src/controls.rs:841`) rejects strings `> 6` digits, `src/campaign/save.rs` adds a ~25-line `push_hex_u64` / `parse_hex_u64` helper (integer/hex only, fixed `[u8; 1024]` stack buffer, `< 420 B` payload, zero `serde`, zero `core::fmt`, zero `flt2dec`).

**Regenerate-on-Load `V1` Schema** (never serializes 24 planet structs):
- `OF_CAMP=V1` (header; unknown version or corrupt value falls back cleanly to `None`, never panics)
- `GALAXY_VER=1`, `SEED=<u64 hex>`, `SIZE_CLASS=<0..2>`, `PLANET_COUNT=<5..24>` (must match regenerated `galaxy.count`)
- `DIFF=<0..2>`, `FACTION=<0..1>`, `TURN`, `CREDITS`, `AI_TIER`, `AI_COOLDOWN`
- `PLAYER_NODE`, `ENEMY_NODE`, `DEFENSE_NODE` (`255` = none), `DEFENSE_IMMUNE_NODE` (`255` = none), `AI_TARGET_NODE` (`255` = none, keeps Sensor Relay preview stable across reloads) — all validated `< PLANET_COUNT` (or `255`)
- **`OWNED_MASK=<u64 hex>` (48 bits, 2 bits/planet: `00 = Neutral`, `01 = Vanguard`, `10 = Dominion`)**
- **`SITE_MASK=<u64 hex>` (48 bits, 2 bits/planet: bit `0` = Site 1 captured by player, bit `1` = Site 2 captured by player; cleared when planet ownership flips)**
- `P_HULL_PCT`, `P_SUB_MASK`, `E_HULL_PCT`, `E_SUB_MASK`
- `UNLOCK_MASK` (bit `0` = `Jet`, bit `1` = Elite), `MK2_MASK` (`6` bits), `WEAP.0..5`, `PENDING_ORDERS`

**Platform Bridges & Test Guard:**
- `campaign_persist_enabled: bool` defaults **`false`** in `Simulation::new*` (enabled only in interactive runtime entrypoints, preserved across `rebuild_map`) so `cargo test` **never** reads/writes `$HOME`.
- **macOS:** `~/.config/orbital-front/campaign.cfg`.
- **Web (WASM):** `of_campaign_export(out_ptr, cap) -> usize`, `of_campaign_import(ptr, len)`, and `FLAG_CAMPAIGN_DIRTY = 1 << 4` in `of_frame` (`src/web.rs:690`), documented in `web/wasm/ABI.md`; `web/app.js` imports `localStorage.orbital_front_campaign` at boot and saves whenever dirty.
- **Android:** load `<configDir>/campaign.cfg` in `nativeInit`, write when dirty inside `nativeFrame` (**0 JNI ABI changes**).

---

## 8. Phased Implementation Plan & Verification Gates

| Slice | Scope | Acceptance Gates |
|---|---|---|
| **Slice 1: Headless Core & Persistence** | Raise BOTH `ci.yml` & `release.yml` caps (`1536 KiB`), `src/campaign/{mod,galaxy,rules,save}.rs`, `controls.rs` helper visibility | Unit tests: `N ∈ {5..=18}` connectivity/MST/degree/BFS-hop/biome-deal/perk-guarantee invariants, `core >= 1` (`S >= 8`) & `Indoor <= 25%`, duplicate-free naming across 100 seeds, 3-state `OWNED_MASK` + `SITE_MASK` + `AI_TARGET_NODE` `V1` hex round-trip & corruption/`GALAXY_VER` fallback, economy/damage-cap math, `campaign` & `persist_enabled` survive `rebuild_map()`, `cargo test` never touches `$HOME`, `0` `flt2dec` |
| **Slice 2: Title Entry + `[M]` 2D Campaign Loop** | `GamePhase::Campaign`, `TitleButton::Campaign`, Campaign Entry + `[M]` 2D map/bay, battle launch/return, Campaign Pause (`RETREAT TO ORBIT` / `SAVE & TITLE`), `cruiser_ops` spawn patch, `hud/mod.rs:45` & `grass_field` guards, Web (`ABI.md` + `app.js`) & Android save bridges | Playable end-to-end campaign via `[M]`; `TitleLayout` overlap + glyph bounds tests pass at `800×600`, `1280×720`, `2400×1080`; PRD 064 touch-only test asserts zero keyboard prefixes; 2-tick `step_capital_ship_dynamics` test with `offline_mask = 0b0101` & `apply_match_shock = true` emits zero false alerts/explosions/ticket shock; Web & Android save/load smoke pass |
| **Slice 3: 3D Free-Roam Sector Hub + 5 Biome Planets + Warp Dive** | `src/campaign/hub.rs`, `MeshId::HubPlanet*` (`44 → 49` + `OPAQUE_DRAW_ORDER` + `MESH_BACKFACE_CULLABLE_MASK` + `webgl2.js` `CULL_MASK_HI`), dual `ShieldDome` halos, rings/asteroids/slipstream boost lanes/distress flares/drop rings, fullscreen `HudQuad` warp flash + `fx_params.z` streaks + audio/haptics, unlocked-cursor/gamepad + mobile Drag-Orbit & Tap-Autopilot-Cruise | All 5 `HubPlanet*` meshes pass `audit_closed_solid_meshes_watertight_ccw_winding`; `N = 24` stress test confirms `<= 20` lights, `< 400` HUD quads, `< 400` instances, `r <= 3,200 m`; mobile touch tap-to-cruise + drag-orbit tests pass; warp center reaches `alpha = 1.0` during `rebuild_map`; headless Metal + WebGL2 + Android emulator screenshots verified |
| **Slice 4: City Skyline Upgrade & Polish** | `MapSize`-safe `city_skyline` ring, paved plazas/avenues, emissive canopy gates, dedicated **`did == 17`** world-space skyscraper windows in `shaders.rs` & `glsl_es3.rs` (leaving Capital Cruiser `did == 4` and armor `did == 15` untouched!), `LightingMood`, battle-scar warning pills | `Small`/`Medium`/`Large` clearance tests prove zero tower clipping into bases, landing pad corridors, or mountain rings; Capital Cruiser `did == 4` visually unchanged; `MAX_ARCH_VISUALS`, `MAX_NAV_NODES`, `MAX_DRESSING_VISUALS`, `MAX_POINT_LIGHTS` all stay within bounds; Metal + WebGL2 + Android emulator lookdev screenshots verified; CI green under `1536 KiB` cap |

### Explicit Non-Goals (Deferred Past v1)
- Online/co-op campaign (`server/` remains pure skirmish).
- Standalone pure-space skirmish nodes without a ground/indoor `World`.
- Forced mid-transit random ambushes inside the 3D hub.
- Walkable multi-story skyscraper interiors, stairs, elevators, or destructible towers.
- Animated-cloud `did == 6` multi-biome hub planet shader LUT.
- Multi-fleet micromanagement, forced skip-turn drydock lockouts, NG+ power carryover, 4X tech trees, diplomacy, or cutscenes.
- New `512×512` PBR texture atlases or external crates.
