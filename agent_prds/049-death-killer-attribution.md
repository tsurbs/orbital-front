# PRD 049: Death Killer Attribution Model & Redeployment "ELIMINATED BY" Banner Card

## 1. Objective

Give players immediate, unmistakable feedback on **who killed them and how** whenever they die in **ORBITAL FRONT** — across both **Single-Player / Hybrid AI** and **Google Cloud Multiplayer** — by capturing exact killer identity, weapon/ordnance/hazard cause, faction, human-player status, and headshot flag into a zero-allocation `DeathAttribution` model and rendering a sleek, high-contrast **"ELIMINATED BY ..."** banner card cleanly at the top of the `GamePhase::Respawn` Redeployment overlay.

## 2. Guardrails & Budgets

- **Zero New Crates**: No changes to `Cargo.toml` or `server/Cargo.toml`.
- **Byte-Identical Shared Protocol**: `src/net/protocol.rs` and `server/src/protocol.rs` remain completely untouched (`diff -u src/net/protocol.rs server/src/protocol.rs` stays empty).
- **Zero Per-Frame Heap Allocations**: Fixed-size `Copy` `DeathAttribution` buffers (`[u8; 32]` + `[u8; 28]`), zero `String` allocations on hot death/HUD paths.
- **Strict Code Quality Invariants**:
  - `0` raw `objc_msgSend` calls in `src/`.
  - `0` exported `core::num::flt2dec` symbols in the stripped release binary.
  - Stripped release binary cleanly `< 1088 KiB` (`1,114,112` bytes) CI budget.
  - Pure uppercase ASCII (`32..=95`) for all killer names, cause labels, badges, and HUD strings.

## 3. Zero-Alloc `DeathAttribution` Data Model (`src/types.rs`)

Add a `Copy`, fixed-size `DeathAttribution` struct to `src/types.rs` and expose `pub death_info: DeathAttribution` on `HudState`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeathAttribution {
    pub active: bool,
    pub killer_name: [u8; 32],
    pub killer_len: u8,
    pub cause_label: [u8; 28],
    pub cause_len: u8,
    pub killer_faction: Faction,
    pub headshot: bool,
    pub is_human_player: bool,
}
```

- `Default` initializes `active: false`, zeroed byte buffers, `killer_len: 0`, `cause_len: 0`, `killer_faction: Faction::Neutral`, `headshot: false`, `is_human_player: false`.
- Constructors:
  - `DeathAttribution::new(killer: &str, cause: &str, faction: Faction, headshot: bool, is_human: bool) -> Self`
  - `DeathAttribution::from_parts(killer_parts: &[&str], cause_parts: &[&str], faction: Faction, headshot: bool, is_human: bool) -> Self`
  - `DeathAttribution::from_fixed_killer(killer_raw: &[u8], cause_parts: &[&str], faction: Faction, headshot: bool, is_human: bool) -> Self`
- Sanitization folds lowercase `a..=z` to `A..=Z`, maps `\t` to space, drops all bytes outside ASCII `32..=95`, trims leading/trailing spaces, truncates cleanly to buffer bounds (`32` / `28`), and sets exact `killer_len` / `cause_len`.
- Zero-alloc slice helpers: `killer_bytes()`, `cause_bytes()`, `killer_str()`, `cause_str()`, and `clear()`.

## 4. Complete Killer Attribution Matrix (`src/world/`, `src/ai/`, `src/sim/`)

### 4.1 1-Byte `ProjectileSource` Tag (`src/world/entities.rs`)
Add `pub source: ProjectileSource` (`#[repr(u8)]`, 1 byte, `Default::Inferred`) to `Projectile` so every bolt, rocket, mortar shell, tank cannon round, fighter laser, and cruiser turret salvo carries its exact origin:

| `ProjectileSource` | Killer Name Example | Cause Label Example |
|---|---|---|
| `InfantryTrooper`..`InfantryAegis` | `DOMINION MARKSMAN`, `DOMINION HEAVY`, `DOMINION TROOPER` | Weapon spec name (`PULSE RIFLE`, `PLASMA MORTAR`, `CHARGE RAIL RIFLE`, `MARKSMAN DMR`, `ROTARY CHAINGUN`, `ARC SCATTERGUN`, etc.) or ordnance (`LONGSHOT RIFLE`, `THERMAL FRAG`, `AV ROCKET`, `EMP ROCKET`, `BLASTER FIRE`) |
| `CruiserMarine` | `IDS SOVEREIGN MARINE`, `VCS RESOLUTE MARINE` | `BLASTER RIFLE`, `HEAVY BLASTER` |
| `HoverTank` | `DOMINION HOVER TANK`, `VANGUARD HOVER TANK` | `MAIN CANNON`, `GUIDED MISSILE`, `COAXIAL BLASTER` |
| `StarfighterInterceptor` / `Striker` / `Bomber` | `DOMINION INTERCEPTOR`, `DOMINION STARFIGHTER`, `DOMINION BOMBER` | `LASER CANNONS`, `CONCUSSION MISSILE`, `PROTON TORPEDO` |
| `CruiserTurretHeavy` | `IDS SOVEREIGN`, `VCS RESOLUTE` | `TURBOLASER TURRET` |
| `CruiserTurretPointDef` | `IDS SOVEREIGN`, `VCS RESOLUTE` | `POINT DEFENSE TURRET` |
| `CruiserBroadside` | `IDS SOVEREIGN`, `VCS RESOLUTE` | `HEAVY TURBOLASER` |
| `SelfPlayer` | `SELF` (`Faction::Neutral`) | Ordnance/weapon label |

When `source == ProjectileSource::Inferred` (e.g. legacy/synthetic projectiles), attribution cleanly infers shooter class/vehicle and weapon label from `ProjectileKind` and `faction`.

### 4.2 Single-Player & Hybrid AI Death Paths
1. **Infantry Direct Projectile Hit (`src/sim/combat.rs`)**: Records `death_attribution_from_projectile(&proj, headshot)` on lethal hit against `t.is_player`.
2. **Infantry Splash Detonation (`src/sim/combat.rs::detonate_splash`)**: Records `death_attribution_from_projectile(proj, false)` on lethal splash against `t.is_player`.
3. **Piloted Starfighter Destruction (`src/sim/combat.rs`, `src/sim/flight.rs`, `src/sim/mod.rs`)**:
   - Enemy projectile/turret kill -> records exact shooter (`DOMINION STARFIGHTER` / `IDS SOVEREIGN` + weapon/turret).
   - High-speed terrain/obstacle collision (`starfighter_impact_damage` lethal) -> `FLIGHT HAZARD` / `TERRAIN IMPACT` (`Faction::Neutral`).
   - Transitions player cleanly to `GamePhase::Respawn` on the same tick via `handle_destroyed_player_starfighter`.
4. **Piloted Hover Tank Destruction (`src/sim/combat.rs`, `src/sim/tank.rs`, `src/sim/mod.rs`)**:
   - Enemy direct or splash kill -> records exact shooter (`DOMINION HOVER TANK`, `DOMINION HEAVY`, etc. + weapon).
   - Fallback non-combat tank loss -> `HAZARD` / `VEHICLE DESTROYED` (`Faction::Neutral`).
5. **Environmental Hazards (`src/sim/mod.rs`)**:
   - Molten Lava pool (`28 HP/s` on foot) -> `HAZARD` / `LAVA POOL` (`Faction::Neutral`).
   - Lethal Fall Impact (`pre_land_vy < -24.0 m/s`, scaled `(speed - 24.0) * 6.0` so normal jumps and `-12.5 m/s` hard landings stay damage-free) -> `HAZARD` / `FALL IMPACT` (`Faction::Neutral`).

### 4.3 Multiplayer Remote Human Death Paths (`src/sim/multiplayer.rs`)
- **`ServerMsg::HitConfirm { attacker_id, victim_id, killed: true, headshot, .. }`** (where `victim_id == local_player_id`):
  - Looks up `attacker_id` in `self.remotes` to extract real **CALLSIGN**, `faction`, and vehicle/class context (`DOMINION STARFIGHTER`, `DOMINION HOVER TANK`, `DOMINION MARKSMAN`, `DOMINION HEAVY`, etc.), setting `is_human_player: true` and `headshot`.
  - Falls back cleanly to `"ENEMY PLAYER"` / `"BLASTER FIRE"` if the attacker snapshot has not arrived yet.
- **`ServerMsg::KillEvent { killer_id, killer_name, victim_id, killer_faction, headshot, .. }`** (where `victim_id == local_player_id`):
  - Enriches/updates `death_info` with the server-authoritative `killer_name` callsign, `killer_faction`, `headshot`, `is_human_player: true`, and best known vehicle/class cause from `self.remotes` (preserving an existing rich cause if the remote left).

### 4.4 Lifecycle Clearing
`death_info` is cleared (`active = false`) cleanly on:
- Player deploy (`Simulation::respawn_player`),
- Match restart (`Simulation::reset_match`),
- Map rebuild (`Simulation::rebuild_map`),
- Returning to Title (`Simulation::return_to_title`).

## 5. Redeployment Overlay "ELIMINATED BY" Banner Card (`src/types.rs`, `src/render/hud.rs`)

### 5.1 Non-Overlapping Pure-Math Layout (`respawn_layout::RespawnLayout`)
Extend `RespawnLayout` with `pub killer_card: Option<UiRect>` and `from_logical_for(vw, vh, scale, has_killer)` / `from_screen_for(w, h, has_killer)` (shared by both `Simulation::step` hit-testing and `draw_respawn_overlay` rendering):

- When `has_killer == false`: unchanged `760x476` modal (`my = 174` at 720p logical).
- When `has_killer == true`: expanded `760x534` modal centered cleanly below the Top Conquest Bar (`y = 36..99`):
  - `modal`: `x = (vw - 760) * 0.5`, `y = ((vh + 104 - 534) * 0.5).max(110.0)` (`145..679` at `720p` logical — `46 px` below top Conquest bar, `41 px` above screen bottom).
  - `REDEPLOYMENT` header & divider: `y = my..my + 42`.
  - `killer_card`: `x = mx + 16`, `y = my + 50`, `w = 728`, `h = 48` (`8 px` below divider, `10 px` above columns).
  - `map_panel` (left) & `zone_info` / `2x3 class_cards` / `weapon_strip` / `deploy_btn` (right): start at `col_y = my + 108`, end cleanly at `my + 518` (`16 px` inner bottom padding).

### 5.2 Banner Visual Hierarchy
- Faction-colored glass fill, panel corner brackets, and bold `4.5 px` left accent stripe (`Dominion` = crimson, `Vanguard` = cyan, `Neutral`/Hazard = amber).
- Crisp tactical diamond emblem on the left.
- Headline (`S15`, auto-stepping to `S13` only for extreme `>28`-char names at 720p): `ELIMINATED BY ` (faction label tint) + `<KILLER_NAME>` (crisp white).
- Subtitle (`S10`): `WEAPON // <CAUSE_LABEL>` for combat killers, or `CAUSE // <CAUSE_LABEL>` for neutral hazards.
- Right-aligned status pills (`22 px` tall, vertically centered, strictly clear of left text):
  - `[PLAYER]` (cyan-bordered dark navy pill with gold text) when `is_human_player == true`.
  - `[HEADSHOT]` (amber/red pulsing pill with warm amber text) when `headshot == true`.

## 6. Verification & Visual QA Plan

1. **Unit & Integration Tests (`cargo test`)**:
   - `DeathAttribution` ASCII sanitization, case folding, trimming, truncation (`32`/`28`), and `clear()`.
   - Single-player lethal attribution for enemy Trooper, Marksman, Hover Tank, Starfighter, Cruiser Turret, Fall Impact, and Lava Pool.
   - Multiplayer lethal attribution via `HitConfirm { killed: true }` + `KillEvent` enrichment (callsign, `is_human_player = true`, faction, vehicle context, `headshot = true`).
   - Clearing `death_info` on respawn deploy, `reset_match`, `rebuild_map`, and `return_to_title`.
   - `RespawnLayout` + `build_hud_quads` strict non-overlap & bounds verification at `1280x720`, `1920x1080`, `2560x1440`, and `3024x1964` with `death_info.active == true` (including `[PLAYER]` + `[HEADSHOT]` badges) and pure ASCII `32..=95`.
2. **1920x1080 Metal Visual QA Captures** (inspected at high resolution):
   - `01_respawn_mp_headshot_kill_card.png`: Redeployment screen showing `ELIMINATED BY RED_BARON` + `[PLAYER]` + `[HEADSHOT]` + `WEAPON // DOMINION STARFIGHTER`.
   - `02_respawn_sp_ai_kill_card.png`: Redeployment screen showing single-player death (`ELIMINATED BY DOMINION MARKSMAN` + `WEAPON // LONGSHOT RIFLE`).
3. **CI & Release Verification**:
   - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo test --manifest-path server/Cargo.toml`, `diff -u src/net/protocol.rs server/src/protocol.rs`, and `cargo build --release` (`< 1088 KiB`, `0` `flt2dec`, `0` `objc_msgSend`).
