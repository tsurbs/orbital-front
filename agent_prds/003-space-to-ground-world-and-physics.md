# PRD 003: Space-to-Ground World & Physics

## 1. Continuous Unified Coordinate System

**Zero loading screens, zero level transitions.** The entire battlefield from canyon floor to low orbit exists in one right-handed Y-up meter-scale world:

- **X / Z**: Horizontal battlefield plane (`-1200 m .. +1200 m` active combat zone; terrain extends as a sculpted outer apron to `±6000 m` curving downward at the edges to simulate planetary curvature).
- **Y (Altitude)**:
  - `y = 0 m .. 160 m`: **Ground / Canyon & Citadel Battlefield**
  - `y = 160 m .. 900 m`: **Low Atmosphere** (air-to-ground strafing runs, dogfights over canyon ridges)
  - `y = 900 m .. 1700 m`: **Cloud Deck** (volumetric sunlit cloud banks, visual punch-through)
  - `y = 1700 m .. 3000 m`: **Upper Atmosphere / Re-Entry Zone** (thinning air, plasma heating during high-speed descent)
  - `y = 3000 m .. 5500 m`: **Low Orbit** (orbital cruisers, asteroid clusters, 6DOF capital ship assault)

## 2. Sculpted Terrain (`src/terrain_math.rs`)

Both `procgen` (terrain mesh builder) and `world`/`sim` (ground collision, placement, raycasting) call the **exact same deterministic analytical functions** in `src/terrain_math.rs`:
- `terrain_height(x: f32, z: f32) -> f32`
- `terrain_normal(x: f32, z: f32) -> Vec3`

### Landmarks & 5 Ground Command Posts
The battlefield features a symmetrical-yet-dramatic Battlefront layout along a central valley flanked by canyon mesas and a raised central Citadel plateau:

| ID | Name | Approx `(x, z)` | Elevation | Initial Owner | Features |
|---|---|---|---|---|---|
| CP 0 | **Vanguard Forward Base** | `(0, -680)` | `~26 m` | Vanguard (Blue) | Twin starfighter landing pads, bunkers, supply towers |
| CP 1 | **West Canyon Outpost** | `(-520, -140)` | `~44 m` | Vanguard (Blue) | Elevated mesa ridge, sniper overlook, landing pad |
| CP 2 | **Central Citadel** | `(0, 0)` | `~58 m` | Neutral | Commanding raised fortress plateau with ramped approaches & tall beacon |
| CP 3 | **East Mesa Battery** | `(520, 140)` | `~44 m` | Dominion (Red) | Fortified canyon ridge, anti-air tower, landing pad |
| CP 4 | **Dominion Garrison** | `(0, 680)` | `~26 m` | Dominion (Red) | Twin starfighter landing pads, bunkers, garrison gate |

- Every Command Post and Landing Pad coordinate has a smooth flattened plateau baked directly into `terrain_height(x, z)` so buildings, pads, parked starfighters, and troopers sit cleanly on level ground without floating or clipping.
- Every Command Post displays a **tall holographic vertical beam/beacon** (visible from both across the canyon and from high altitude) colored by faction ownership (Blue = Vanguard, Red = Dominion, White/Amber = Neutral, pulsing when contested).

## 3. Orbital Arena (`y ≈ 3400 m – 4600 m`)

Two massive opposing **Capital Cruisers** (~`480 m` long) face off across an orbital debris/asteroid belt directly above the ground battle:

- **Vanguard Cruiser (`VCS Resolute`)**: Positioned around `(-420, 3600, -520)` facing toward the Dominion cruiser.
- **Dominion Dreadnought (`IDS Sovereign`)**: Positioned around `(420, 3600, 520)` facing toward the Vanguard cruiser.

### Open Hangar Bays & Destructible Subsystems
Each Capital Cruiser includes:
1. **Open Illuminated Landing Hangar**: Recessed ventral/side bay with glowing blue/red guidance strips. A player flying a starfighter into the hangar bay decelerates smoothly, can land and disembark (`E`) on the deck, or launch straight out into orbital combat and dive all the way to the canyon below!
2. **4 Destructible External Subsystems** (each with independent HP, glowing visual target core, and tactical payoff):
   - **Shield Generator** (dorsal twin domes): While alive, regenerates cruiser hull shield; destroying it drops the cruiser's main shields and grants a large ticket penalty to the enemy.
   - **Command Bridge** (towering superstructure): High-value structural target; destroying it reduces enemy cruiser fire accuracy and drains enemy tickets.
   - **Main Engine Array** (aft glowing ion bells): Destroying it cripples cruiser mobility visuals and spawns persistent smoke/fire VFX.
   - **Turbolaser Batteries** (port/starboard heavy turrets): Actively fire glowing capital-scale bolts across orbit and occasional orbital strikes; destructible to reduce incoming fire.

## 4. Seamless Flight & Infantry Physics

### 4.1 Infantry Physics
- Ground-clamped movement using `terrain_height` + obstacle/pad collision (`Aabb` / height platforms including cruiser hangar decks).
- Sprint (`Shift`), Jump / Short Jetpack Boost (`Space`), Crouch (`C`), slope speed modulation, and smooth 3rd-person / 1st-person (`V`) camera spring arm with terrain clearance.

### 4.2 Starfighter Seamless Atmospheric-to-Orbital Flight
Boarding any friendly or neutral parked starfighter with `E` smoothly transitions the camera without cuts:
- **VTOL / Hover Mode** (low speed near ground or inside hangar): Vertical lift (`Space`) / descend (`Ctrl`/`C`), gentle auto-leveling, crisp landing detection on landing pads or hangar decks.
- **Atmospheric Flight Mode** (`0 – 2600 m`): Responsive pitch/yaw/roll mouse-aim steering, throttle control (`W`/`S`), afterburner boost (`Shift`) with FOV kick and exhaust flare, aerodynamic drag and banked turn feel.
- **Cloud Punch-Through (`900 – 1700 m`)**: Camera turbulence micro-shake + cloud mist transition.
- **Atmospheric Re-Entry (`1700 – 3000 m` descending at high speed)**: Triggers `reentry_intensity` plasma glow around nose/screen edges and roaring re-entry audio (`ReentryWhoosh`).
- **Orbital Flight Mode (`> 2600 m`)**: Reduced aerodynamic drag, crisp 6DOF strafe (`A`/`D` lateral, `Space`/`Ctrl` vertical), boost sprints up to `380 m/s` so climbing from the canyon floor (`y = 30 m`) to the Capital Cruisers (`y = 3600 m`) takes an exhilarating **12–16 seconds** at boost!
- **Space-to-Ground Diving**: Diving from `3600 m` to strafe the Central Citadel takes **10–14 seconds**, complete with re-entry glow, cloud burst, and immediate air-to-ground weapon engagement.
