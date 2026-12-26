# PRD 005: HUD, UX & Visual Verification

## 1. Battlefront-Inspired Modern HUD

Rendered crisply in Metal using GPU-instanced vector primitives and our procedural bitmap font (`src/render/`), driven purely by `HudState` in `SceneSnapshot`:

### 1.1 Always-On Tactical Elements (In-Game)
- **Top Center Bar**:
  - Vanguard Coalition (Blue) vs. Iron Dominion (Red) **Reinforcement Ticket Counters** + horizontal progress bars.
  - **5 Command Post Diamonds** between the ticket bars, color-coded by owner with live capture pulse ring.
  - **Dual Capital Cruiser Integrity Bars** (Hull + Shield micro-bars) subtly tucked directly below the ticket header (prominent when in flight/orbit).
- **Bottom-Left Cluster**:
  - **Dynamic Radar Minimap**: Switches smoothly between Ground Tactical Radius (`350 m` showing Command Posts, friendly/enemy troops, parked ships) and Orbital Tactical Radius (`1800 m` showing Capital Cruisers, subsystems, enemy fighters) based on altitude / vehicle mode.
  - **Kill Feed / Objective Log**: Last 4 recent combat & capture events fading cleanly above the radar.
- **Bottom-Right Cluster**:
  - **Player Health & Deflector Shield Bars**, Weapon Heat Bar, Active Class / Ship Name, and Secondary Ability / Torpedo Cooldown.
- **Flight & Altitude Telemetry (Active in Starfighter / High Altitude)**:
  - Right-of-reticle **Altitude Ladder** (`ALT 2480 M`) and **Flight Regime Badge** (`GROUND`, `LOW ATMO`, `CLOUD DECK`, `RE-ENTRY`, `LOW ORBIT`).
  - Left-of-reticle **Speed Indicator** (`SPD 245 M/S`) + **Boost Energy Bar**.
  - **Target Lead Pip** & **Missile Lock Diamond** projected onto the locked enemy fighter or Capital Cruiser subsystem.
- **Center Screen**:
  - Crisp dynamic crosshair (infantry bloom reticle or starfighter pitch/aim chevron).
  - **Hit Confirmation Marker** (`X` flash on hit, red/gold flash on kill/subsystem destruction).
  - **Context Interaction Prompt**: e.g. `[E] BOARD VANGUARD INTERCEPTOR` or `[E] DISEMBARK` when in range.
  - **World-Space Objective Markers**: Projected diamond icons with distance readouts for Ground Command Posts and Orbital Capital Ship subsystems.

### 1.2 Screens & Overlays
- **Title Overlay** (`GamePhase::Title`): Live animated flyover camera circling the active ground-to-orbit battle in the background! Crisp `ORBITAL FRONT` emblem, `[ENTER / CLICK] DEPLOY TO BATTLE`, concise keybind strip (`WASD` Move/Fly, `Mouse` Aim, `LMB/RMB` Fire/Missile, `E` Board/Exit Ship, `V` 1st/3rd Cam, `1-4` Class, `F3` Telemetry).
- **Respawn / Class Select Overlay** (`GamePhase::Respawn`): Quick 1-click or `1-4` class selector and Command Post spawn picker.
- **Victory / Defeat Banner** (`GamePhase::Victory` / `GamePhase::Defeat`): Match summary (kills, captures, subsystems destroyed) + `[R] PLAY AGAIN`.
- **Live Telemetry Overlay (`F3` toggle)**: Compact translucent top-left panel showing `FPS`, `frame_ms (p50/p95/p99)`, `sim_ms`, `render_ms`, `draw_calls`, `instances`, `altitude`, `regime`, and `position`.

## 2. Deterministic Visual Verification (`--capture-dir`)

Running `orbital-front --capture-dir <dir>` renders a **7-shot visual verification tour** deterministically using real `sim` world geometry, real `procgen` meshes, real `render` Metal HDR/shadow/atmosphere/HUD pipelines, and writes PNGs to `<dir>/`:

| Shot File | Camera Viewpoint | What It Verifies |
|---|---|---|
| `01_title_overview.png` | Elevated sweeping angle over the Central Citadel looking up toward the cloud deck and orbital cruisers | Composition, title overlay, terrain silhouette, atmospheric depth, distant orbital silhouettes |
| `02_ground_combat.png` | 3rd-person over-the-shoulder trooper at Central Citadel mid-firefight | Trooper silhouette, PBR canyon terrain, Command Post beacon, blaster bolts + bloom, shadows, infantry HUD |
| `03_landing_pad_boarding.png` | Ground trooper standing next to Vanguard Interceptor on Vanguard Forward Base landing pad | Flat landing pad alignment, starfighter mesh detail, `[E] BOARD` prompt, bunkers & lighting |
| `04_low_atmo_dogfight.png` | Chase cam behind Vanguard Interceptor banking above canyon valley engaging Dominion Strikers | Flight HUD, target lead pip, canyon vistas below, sunlit terrain shadows, laser trails |
| `05_cloud_deck_climb.png` | Steep upward climb punching through the `900–1700 m` sunlit cloud deck toward darkening blue sky | Volumetric cloud puffs, Rayleigh/Mie scattering transition, altitude HUD (`CLOUD DECK`), thruster glow |
| `06_orbital_cruiser_battle.png` | Low orbit (`y ~ 3600 m`) flanking the Vanguard & Dominion Capital Cruisers exchanging broadsides over curved planet horizon | Massive cruiser silhouettes, destructible subsystem glow, open illuminated hangar, curved glowing planet atmosphere below, starfield |
| `07_reentry_dive.png` | High-speed dive (`y ~ 2100 m`) descending through upper atmosphere toward the ground battle below | Re-entry plasma vignette, speed lines, transition back toward sunlit cloud deck & canyon floor, `F3` telemetry overlay enabled |

### Live Window Verification
In addition to headless offscreen captures, final verification launches the live macOS `AppKit` + `CAMetalLayer` window and captures an actual desktop window screenshot to confirm swapchain presentation, Retina backing scale, window chrome, and input responsiveness.
