# PRD 070: Seamless Ground -> Space -> 3D Galaxy Orbital Breakout Warp & Friendly World Landing/Patrol

## 1. Goal & Player Experience

Make **Galactic Campaign** feel **100% continuous from boots-on-the-ground -> starfighter takeoff -> high orbit -> 3D galaxy -> next planet -> ground**.

Players can:
1. Board any starfighter on a ground landing pad, indoor launch hangar, or orbital cruiser hangar and **fly straight up out of orbit (`y >= 3,500 m` escape altitude, or press `JUMP TO SECTOR` once in high orbit `y >= 2,900 m`)** to trigger a **reverse `1.3 s` Warp-Out** directly back into their cockpit inside the **3D Sector Flight Hub** just outside that planet — facing outward with brisk forward cruise velocity (`~220 m/s`) toward the rest of the sector.
2. **Land & patrol on friendly / liberated worlds (`LAND / PATROL`)** from both the 3D Sector Flight Hub and `[M]` 2D Tactical Map, exploring the planet's full biome/city/outpost with friendly garrison troopers, friendly hover tanks, friendly orbital flagship, and parked boardable starfighters (`>= 2` guaranteed) — with **zero enemies, zero ticket drain, zero premature Victory/Defeat, and zero campaign penalty** when flying back out to the 3D galaxy or returning via Pause.

---

## 2. Reverse `1.3 s` Warp-Out Contract (`WarpKind` & `WarpState`)

`WarpState` (`src/campaign/mod.rs`) supports bidirectional transitions via `WarpKind`:
- `WarpKind::ToBattle { node_idx: u8, site_idx: u8, patrol: bool }`: 3D Sector Flight Hub -> Planet battle or friendly patrol.
- `WarpKind::ToHub { from_node: u8, patrol: bool }`: Planet high orbit -> 3D Sector Flight Hub outside `from_node`.

Exact `1.30 s` choreography shared in both directions:
1. **`0.00–0.45 s` (Ramp-Up)**:
   - `camera_fov_deg`: `70° -> 106°` (quadratic ease).
   - `fx_params.z` (`speed_factor`): `0.0 -> 1.0`.
   - Fullscreen `HudQuad` cyan-white flash (`0xD9F4_FFFF`): `alpha 0.0 -> 1.0` (smoothstep).
   - Fires `ReentryWhoosh` + `ShipBoard` audio and `VehicleBoard` (trackpad) + `AfterburnerPulse` (rumble) haptics.
2. **`0.45–0.75 s` (Opaque Hold & Atomic Transition)**:
   - Holds `alpha == 1.0` (`100%` opaque center) and executes the transition once (`!swapped -> swapped = true`):
     - **`WarpKind::ToBattle`**: invokes `launch_campaign_battle_mode(node_idx, site_idx, patrol)` (`rebuild_map`, GPU swap).
     - **`WarpKind::ToHub`**:
       - If `patrol == true`: zero campaign penalty (`turn`, `credits`, `owners`, flagships unchanged), clears `campaign_patrol = false` and `active_battle = None`, enters `GamePhase::Campaign` (`map_open = false`) outside `from_node`.
       - If `patrol == false` (mid-battle orbital break-off): resolves via `retreat_campaign_battle_to_orbit` (awards salvage `CR`, preserves enemy cruiser battle scars, marks `dirty = true`). If retreat triggers `CampaignEndState::Defeat` (e.g. Veteran Homeworld loss), transitions cleanly to `GamePhase::Defeat`; otherwise enters `GamePhase::Campaign` (`map_open = false`).
       - Whenever entering `GamePhase::Campaign` via `ToHub`, spawns the player's starfighter via `CampaignHubState::spawn_breakout_from_planet(&campaign, from_node)` just outside `from_node`, facing strictly outward away from the planet at `~220 m/s` cruise velocity.
3. **`0.75–1.30 s` (Post-Swap Settle & Fade-Out)**:
   - `HudQuad` flash `alpha`: `1.0 -> 0.0` (smoothstep).
   - `fx_params.z`: `1.0 -> 0.0`, `camera_fov_deg`: `106° -> base_fov` (`~70°` in Hub).
   - During `ToHub`, the hub starfighter glides smoothly outward along its breakout velocity vector before handing back full manual/autopilot control at `1.30 s`.

---

## 3. Starfighter High-Orbit Breakout Mechanics

Tracked on `Simulation`:
- `pub orbital_escape_charge: f32` (`0.0..=1.0`, reset on spawn/respawn, exiting ship, `rebuild_map`, or triggering warp).
- Active **only** when `game_phase == GamePhase::Playing && campaign.active && !campaign.warp.active` and the player is alive and actively piloting a `Starfighter`.

### Altitude Bands
| Band | Altitude (`y`) | Behavior |
|---|---|---|
| Ground / Cloud / Cruiser Combat | `< 2,900 m` | `orbital_escape_charge` decays smoothly (`-dt * 1.2`) to `0.0`; zero interference with ground/cloud/cruiser dogfights; `Enter` / `View` never triggers warp. |
| **High Orbit Ready** | `>= 2,900 m` | Upper-center diegetic HUD prompt appears. Pressing `Key::Enter` (KBM) or `GamepadButton::View` (Gamepad) immediately triggers `start_warp_to_hub(...)` (taking precedence over `MapToggle` on `View`). |
| Hysteresis Deadband | `3,450..3,500 m` | Holds current charge steady (prevents flicker while skimming escape boundary). |
| **Escape Velocity Auto-Charge** | `>= 3,500 m` | Fills `orbital_escape_charge` at `+dt / 2.0` (`2.0 s` full charge; decays `-dt * 1.2` below `3,450 m`). Reaching `1.0` automatically triggers `start_warp_to_hub(...)` across Desktop, Gamepad, and Mobile Touch simply by flying straight up! |

### HUD Prompts (PRD 064 Touch-Clean, Pure Uppercase ASCII `32..=95`)
- **High Orbit Ready (`y >= 2,900 m`, charge `== 0`)**:
  - KBM: `HIGH ORBIT // CLIMB > 3500M OR [ENTER] JUMP TO SECTOR`
  - Gamepad: `HIGH ORBIT // CLIMB > 3500M OR [VIEW] JUMP TO SECTOR`
  - Touch-only: `HIGH ORBIT // CLIMB PAST 3500M TO JUMP TO SECTOR`
- **Escape Velocity Charging (`orbital_escape_charge > 0`)**:
  - Friendly Patrol (cyan bar): `ESCAPING ORBIT // JUMPING TO SECTOR HUB`
  - Active Battle (amber bar): `ESCAPING ORBIT // BREAKING OFF ENGAGEMENT`
- **`ALT` Gauge Marker**: In Campaign mode while piloting a starfighter, the right-flank `ALT` ribbon displays an `ESC 3.5K` marker chip and horizontal rail tick at `3,500 m`.

---

## 4. Friendly World Landing / Patrol Mode

- **Eligibility**: `is_planet_patrol_ready(state, node_idx)` returns `true` iff `owners[node_idx] == player_owner()` and `defense_node != Some(node_idx)`.
- **Hub & 2D Map CTA**:
  - Hostile / Neutral -> `DROP IN` (gold)
  - Active Distress Raid -> `DEFEND` / `DEFEND WORLD` (amber)
  - Friendly Port -> `LAND / PATROL` (cyan-green) with matching cyan-green orbital ring in the 3D Hub.
- **World Setup (`campaign_patrol = true`)**:
  - Rebuilds the planet's full `MapOverrides` (biome, city skyline, outpost/citadel, `LightingMood`, weather).
  - Marks all Command Posts friendly (`player_faction`), sets enemy tickets to `0`, freezes ticket bleed/drain and Victory/Defeat transitions.
  - Clears all enemy AI troopers, enemy AI hover tanks, enemy AI starfighters, and hides/disables the enemy Capital Cruiser while keeping friendly garrison troopers, friendly hover tanks, and the player's Capital Cruiser in orbit.
  - Guarantees `>= 2` parked, alive, immediately boardable friendly starfighters on the ground pads / hangar bays so the player can always take off and fly straight back into the 3D galaxy.
- **Patrol HUD & Pause**:
  - Top HUD replaces hostile ticket pressure with a touch-clean banner: `FRIENDLY PATROL // BOARD SHIP & CLIMB > 3500M FOR GALAXY`.
  - Pause menu replaces `RETREAT TO ORBIT` with `RETURN TO ORBIT` (zero penalty, straight back to 3D Hub) alongside `SAVE & TITLE`.

---

## 5. Verification Gates

1. **Unit Tests (`src/sim/tests/campaign_loop.rs` & `src/render/hud/tests.rs`)**:
   - Cruiser dogfight band (`y = 2,700 m`) never charges `orbital_escape_charge`.
   - Climbing to `y = 3,600 m` for `2.0 s` auto-triggers `WarpKind::ToHub`, holds `alpha == 1.0`, and transitions cleanly to `GamePhase::Campaign` (`map_open = false`) outside `from_node` facing outward (`~220 m/s`).
   - Pressing `Enter` at `y = 3,000 m` triggers immediate `WarpKind::ToHub`; pressing `Enter` at `y = 500 m` does not.
   - Mid-battle orbital breakout awards salvage `CR` (and enters `GamePhase::Defeat` on Veteran Homeworld loss).
   - Friendly planet `LAND / PATROL` spawns `>= 2` parked boardable friendly starfighters, `0` active enemies, zero ticket/victory drain, and climbing past `3,500 m` returns to the 3D Sector Hub with `0` penalty and `turn` unchanged.
   - PRD 064 touch-only test asserts zero keyboard/gamepad key prefixes (`[ENTER]`, `[VIEW]`, `[E]`, `[R]`, etc.) on high-orbit HUD & patrol prompts/pause.
2. **Visual QA**: Headless Metal PNG of high-orbit starfighter with `ESCAPING ORBIT` gauge and `ESC 3.5K` altitude marker at `y = 3,600 m`.
3. **Full Build & Guardrail Gates**: `cargo fmt --check`, 4-target `clippy -D warnings`, root + server `cargo test`, `./scripts/build_web.sh` + `node --check web/*.js`, `./scripts/build_android_apk.sh` (`23/23` JNI symbols), `0` new crates, `0` `objc_msgSend`, `0` `flt2dec`, empty `protocol.rs` diff, macOS release binary `< 1536 KiB`.
