# PRD 053: Online Between-Rounds Map/Side Menu & Mid-Match Side Switching

## 1. Objective

Give online multiplayer matches (**native macOS** and **WASM WebGL2**, rendered identically inside the shared Rust GPU HUD `src/render/hud.rs`) the same full map & faction customization experience between rounds as the Solo Title screen, while enforcing clear, authoritative server rules for when map changes are locked vs. when side switching is permitted:

1. **Between-Rounds Online Intermission Menu (`GamePhase::Victory | GamePhase::Defeat` while online)**:
   - Replaces the offline `REMATCH` banner with a rich **NEXT ROUND // INTERMISSION** panel featuring:
     - Live server-synchronized countdown (`15 s`) and early-launch ready counter (`NEXT ROUND IN 12S // READY 1/2`), launching immediately once all players ready up.
     - Full map customization controls synced live to every peer in the room: `[D] MODE`, `[S] SIZE`, `[M] TERRAIN / LAYOUT`, `[B] BIOME`, `[W] WEATHER`, `[N] SEED` plus a live next-map summary strip.
     - Explicit lock indicator badge: `MAP CONFIG: OPEN` (emerald) while unlocked or `MAP LOCKED // PLAYERS SPAWNED` (amber) once players are spawned into active combat.
     - `[F] SWITCH SIDE` (updates team roster live), `[ENTER] READY UP` (toggle), and `[L / ESC] LEAVE MATCH`.
     - Live human team roster (`VANGUARD` vs `DOMINION` counts, callsigns, K/D, ping).
2. **Authoritative Map-Modification Lock (`map_locked: bool`)**:
   - **UNLOCKED (`map_locked = false`)**:
     - During **Intermission** (`MATCH_PHASE_VANGUARD_WIN` / `MATCH_PHASE_DOMINION_WIN`).
     - During **pre-match** before any player has spawned into active combat (`spawned_player_count == 0`).
   - **LOCKED (`map_locked = true`)**:
     - Immediately once any player spawns into active combat (`MATCH_PHASE_PLAYING` with active spawned players). Any `RoomConfigReq` while locked is rejected by the server with `ServerMsg::Error { code: ERR_MAP_LOCKED, message: "MAP LOCKED // MATCH IN PROGRESS" }`.
     - Automatically unlocks when a round ends (`tickets == 0`) and enters Intermission, proposing `seed + 1` with the current biome/mode/size/terrain/weather.
3. **Mid-Match & Intermission Side Switching (`SwitchSideReq`) — Always Allowed**:
   - Allowed during **Intermission**, during **active combat** (from Online Pause Menu `[F] SWITCH SIDE`), and from **Online Redeployment (`Respawn`)** (`[F] SWITCH SIDE` header pill), even after players have spawned.
   - Protected by a gentle `4.0 s` per-player anti-spam cooldown (`ERR_RATE_LIMITED` / `"SIDE SWITCH COOLDOWN"`).
   - Friendly balance rule: freely allowed whenever `total_players <= 4` (so 2–4 friends can freely team up or split 1v1); for `total_players > 4`, allowed whenever `target_side_count <= other_side_count + 1` (and `< MAX_PLAYERS_PER_ROOM / 2`), otherwise rejected with `ERR_TEAM_FULL` / `"TEAM FULL // BALANCE LOCK"`.
   - Anti-teleport-backstab safeguard: switching sides while alive mid-match updates the player's authoritative faction, cleanly resets vitality/vehicle state without penalizing deaths or tickets, and places the player into `GamePhase::Respawn` to deploy on their new team's Command Post (clearing any stale faction-exclusive `Aegis <-> Infiltrator` class lock).

## 2. Guardrails & Budgets

- **Strict Protocol Byte-Identity**: `diff -u src/net/protocol.rs server/src/protocol.rs` MUST remain strictly empty.
- **Zero New External Crates**: Root `Cargo.toml`, `server/Cargo.toml`, and `web/wasm/Cargo.toml` remain unchanged.
- **Zero Web JS/HTML/CSS Edits**: All UI renders inside Rust GPU `src/render/hud.rs`, automatically benefiting both native macOS Metal and the WASM WebGL2 client without touching `web/*`.
- **Code & Binary Budgets**:
  - `0` raw `objc_msgSend` calls in `src/`.
  - `0` exported `core::num::flt2dec` symbols in release binary.
  - Zero hot-loop heap allocations during `Playing`.
  - Pure uppercase ASCII (`32..=95`) for all wire messages, error texts, notices, and HUD strings.
  - macOS stripped release binary `< 1088 KiB` (`1,114,112` bytes).
  - Clean `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (root, `server`, and `wasm32-unknown-unknown`), and `cargo test` (root + `server`).

## 3. Wire Protocol Extensions (`src/net/protocol.rs` & `server/src/protocol.rs`)

Protocol header version byte remains `PROTOCOL_VERSION = 1` with strictly additive opcodes (`9..=11` C2S, `12..=13` S2C), new error codes (`ERR_MAP_LOCKED = 7`, `ERR_TEAM_FULL = 8`), and an extended `S2C_MATCH_RESET` payload so all clients rebuild the exact agreed-upon next map. Because `S2C_MATCH_RESET` grows from 7 bytes to 12 bytes, Google Cloud Run (`./scripts/deploy_gcp.sh`) MUST be redeployed right alongside merging PR #60 (tests run against localhost `server/` until merge so live v1 sessions remain uninterrupted during review).

### 3.1 New Error Codes
| Constant | Value | Example Wire Message |
|---|---|---|
| `ERR_MAP_LOCKED` | `7` | `"MAP LOCKED // MATCH IN PROGRESS"` |
| `ERR_TEAM_FULL` | `8` | `"TEAM FULL // BALANCE LOCK"` |

### 3.2 New Client -> Server Messages (`ClientMsg`)
| Tag | Variant | Payload Fields (little-endian) |
|---|---|---|
| `9` (`C2S_ROOM_CONFIG_REQ`) | `RoomConfigReq` | `seed: u32, biome: u8, archetype: u8, density: u8, map_size: u8, weather: u8` |
| `10` (`C2S_SWITCH_SIDE_REQ`) | `SwitchSideReq` | `target_faction: u8` (`0 = Vanguard`, `1 = Dominion`) |
| `11` (`C2S_INTERMISSION_READY`) | `IntermissionReady` | `ready: bool` (`0` or `1`) |

### 3.3 New & Extended Server -> Client Messages (`ServerMsg`)
| Tag | Variant | Payload Fields (little-endian) |
|---|---|---|
| `10` (`S2C_MATCH_RESET`) | `MatchReset` (extended) | `new_seed: u32, biome: u8, archetype: u8, density: u8, map_size: u8, weather: u8, winner_faction: u8` |
| `12` (`S2C_ROOM_CONFIG_STATE`) | `RoomConfigState` | `seed: u32, biome: u8, archetype: u8, density: u8, map_size: u8, weather: u8, map_locked: bool, intermission_secs: u8, ready_count: u8, total_players: u8` |
| `13` (`S2C_SIDE_CHANGED`) | `SideChanged` | `player_id: u16, new_faction: u8` |

Note on `archetype` wire encoding:
- When `density != 2` (`Outdoor` or `Mixed`), `archetype` (`0..=4`) selects `MapArchetype::ALL[archetype]`.
- When `density == 2` (`Indoor`), `archetype` (`0..=5`) selects `IndoorLayoutKind::ALL[archetype]`.

## 4. Authoritative Server Rules (`server/src/room.rs`)

### 4.1 Map Lock State Machine (`map_locked: bool`)
- Default `BrokerConfig::rematch_sec = 15.0` (15-second intermission window) and `BrokerConfig::side_switch_cooldown = Duration::from_secs(4)`.
- Each `Room` tracks:
  - Active match config: `seed, biome, archetype, density, map_size, weather`.
  - Next-round proposal config: `next_seed, next_biome, next_archetype, next_density, next_map_size, next_weather`.
  - `map_locked: bool` (initially `false` when room is created with 0 spawned players).
  - `last_intermission_secs: u8` for integer-second countdown broadcasts.
- Each `RoomPlayer` tracks:
  - `has_spawned: bool` (starts `false` on `Join`; flips to `true` when the player first actively spawns/acts in `MATCH_PHASE_PLAYING` via `PlayerState` with `STATE_ALIVE`, `FireEvent`, `DamageClaim`, `CpAction`, or active `RespawnReq`).
  - `intermission_ready: bool` (cleared on round entry & round reset).
  - `last_side_switch: Option<Instant>`.
- Lock transitions:
  1. **Pre-spawn (`MATCH_PHASE_PLAYING` & `spawned_player_count == 0`)**: `map_locked == false`. `RoomConfigReq` updates active & next room config (recomputing `cp_count`, `starting_tickets`, tickets, and CPs) and broadcasts `RoomConfigState`.
  2. **First player spawns in (`has_spawned` flips `true` during `MATCH_PHASE_PLAYING`)**: `map_locked` flips `false -> true`, and server broadcasts `RoomConfigState { map_locked: true, ... }`.
  3. **Active match (`map_locked == true`)**: `RoomConfigReq` is rejected with `ServerMsg::Error { code: ERR_MAP_LOCKED, message: "MAP LOCKED // MATCH IN PROGRESS" }`.
  4. **Match end (`check_victory` transitions into `VANGUARD_WIN` / `DOMINION_WIN`)**:
     - `map_locked = false`, `rematch_timer = rematch_sec` (`15.0`).
     - Initializes next-round proposal (`next_seed = seed.wrapping_add(1).max(1)` + current biome/archetype/density/map_size/weather).
     - Clears `has_spawned` and `intermission_ready` for all players.
     - Broadcasts `RoomConfigState` immediately (and on each integer countdown tick, config change, ready toggle, join, or leave).
  5. **Intermission launch (`rematch_timer <= 0.0` OR `!players.is_empty() && ready_count == total_players`)**:
     - Commits `next_*` into active room config, recomputes `(cp_count, starting_tickets) = map_size_config(map_size)`, resets tickets/CPs/scores, respawns all players (`has_spawned = true`), sets `map_locked = true`, and broadcasts `MatchReset` + `RoomConfigState` + `WorldSnapshot`.
  6. **Room becomes empty**: resets `map_locked = false`.

### 4.2 Side Switching Rules (`handle_switch_side_req`)
1. Validate `target_faction` is `FACTION_VANGUARD (0)` or `FACTION_DOMINION (1)`; else `ERR_INVALID_MSG`.
2. If already on `target_faction`, reply with `ServerMsg::SideChanged` without consuming cooldown.
3. Enforce `side_switch_cooldown` (`4.0 s`); if violated, reply `ERR_RATE_LIMITED` (`"SIDE SWITCH COOLDOWN"`).
4. Balance check:
   - If `room.players.len() <= 4`: always allow (subject to `target_side_count < MAX_PLAYERS_PER_ROOM / 2`).
   - If `room.players.len() > 4`: allow iff `target_side_count <= other_side_count + 1` and `target_side_count < MAX_PLAYERS_PER_ROOM / 2`; else reply `ERR_TEAM_FULL` (`"TEAM FULL // BALANCE LOCK"`).
5. Apply switch:
   - Update `p.faction = target_faction`, record `p.last_side_switch = Some(now)`, remap faction-exclusive slot 5 (`5 <-> 6`), recompute `(max_hp, max_shield)`.
   - If `match_phase == MATCH_PHASE_PLAYING` and `p.alive`: force clean respawn (`p.alive = false`, `p.hp = 0`, `p.shield = 0`, `STATE_ALIVE` cleared, `vehicle_kind = VEHICLE_FOOT`, `p.respawn_timer = 0.0`, no death/ticket penalty). If already dead, preserve existing `p.respawn_timer` so players cannot skip death timers.
   - Broadcast `ServerMsg::SideChanged { player_id, new_faction }` and an immediate `WorldSnapshot`.

## 5. Client & HUD Integration

### 5.1 Multiplayer State (`src/types.rs`, `src/sim/multiplayer.rs`, `src/sim/mod.rs`)
- Zero-alloc `Copy` struct `MpRoomConfig` embedded in `MultiplayerSession` and `HudState`, alongside fixed `[u8; 48]` `mp_notice_text` feedback banner.
- Outbound helpers: `send_room_config_req`, `request_switch_side`, `toggle_intermission_ready`.
- `Simulation::apply_local_side_change(new_faction)`:
  - Updates `world.player_mut().faction`, `world.map.player_faction`, and `map_overrides.player_faction`.
  - Remaps faction-exclusive class `Infiltrator <-> Aegis` (falling back to `Trooper` if locked).
  - If currently in `Playing` or `Paused`: cleanly dismounts any piloted fighter/tank, marks player unspawned with `respawn_timer = 0.0`, clears `death_info`, selects a friendly Command Post for the new faction, and enters `GamePhase::Respawn`.
  - If in `Respawn`: keeps current `respawn_timer` and re-selects a friendly Command Post for the new faction.
  - If in `Victory | Defeat` (Intermission): stays in Intermission menu with updated side so `MatchReset` spawns on the chosen team.
- `pending_match_reset` rebuilds the `World` using `wire_map_overrides(biome, archetype, density, map_size, weather, self.mp.assigned_faction)` and `new_seed`.

### 5.2 Pure-Math Layouts & Rust GPU HUD (`src/types.rs`, `src/render/hud.rs`)
1. **Online Intermission (`menu_layout::IntermissionLayout` / `draw_online_intermission_overlay`)**:
   - Centered `920 x 520` logical modal (`my >= 108.0`, strictly below top Conquest bar).
   - Header: `VICTORY`/`DEFEAT`, match score & stats, live `NEXT ROUND IN XXS // READY X/Y` pill, and `MAP CONFIG: OPEN` / `MAP LOCKED // PLAYERS SPAWNED` status badge.
   - Synced next-map summary banner (`BIOME // TERRAIN_OR_LAYOUT // MODE // SIZE // WEATHER // SEED`).
   - Left column: `2 x 3` clickable map controls (`[D] MODE`, `[S] SIZE`, `[M] TERRAIN/LAYOUT`, `[B] BIOME`, `[W] WEATHER`, `[N] SEED`), full-width `[F] SWITCH SIDE` button, and `[ENTER] READY UP` + `[L] LEAVE MATCH` action row.
   - Right column: shared `draw_mp_roster_panel` showing `VAN X // DOM Y` split and live per-player callsign, side, K/D, and ping.
2. **Online Pause Menu (`menu_layout::OnlinePauseLayout` / `draw_online_pause_overlay`)**:
   - Adds `[F] SWITCH SIDE` button cleanly between `[ESC / P] RESUME` and `[H] HAPTICS`, plus a subtle `MAP LOCKED IN MATCH // CHANGE MAP BETWEEN ROUNDS // SIDE SWITCHING ALWAYS OPEN` notice card below `[L] LEAVE MATCH`.
3. **Online Redeployment (`respawn_layout::RespawnLayout` / `draw_respawn_overlay`)**:
   - Adds a clickable `[F] SWITCH SIDE` pill in the top-right header band (`y = m.y + 8..36`, strictly above the `m.y + 42` divider and `m.y + 50` killer attribution card) while online.
   - In online `GamePhase::Respawn`, `[F]` triggers side switching rather than CP F selection (CP F remains clickable and navigable via Tab/Arrows/Gamepad).

## 6. Verification Plan

1. **Protocol Roundtrip & Fuzz Tests (`src/net/protocol.rs` == `server/src/protocol.rs`)**:
   - Roundtrip, prefix-truncation, trailing-byte, invalid-bool, and `diff -u` byte-identity verification for `RoomConfigReq`, `SwitchSideReq`, `IntermissionReady`, `RoomConfigState`, `SideChanged`, and extended `MatchReset`.
2. **Server Room Authoritative Tests (`server/src/room.rs`)**:
   - Intermission map modification succeeds, propagates `RoomConfigState` to all peers, early-launches when all ready, and `MatchReset` carries the exact chosen seed/biome/archetype/density/map_size/weather.
   - Pre-spawn map modification succeeds before players spawn, then locks immediately once a player spawns (`STATE_ALIVE`), rejecting subsequent `RoomConfigReq` with `ERR_MAP_LOCKED`.
   - Side switching succeeds during both intermission and active mid-match combat (free switching for `<= 4` players, balance lock for `> 4` players, `4 s` cooldown enforcement, clean respawn state reset without death/ticket penalty).
3. **Client Simulation & HUD Layout Tests (`src/types.rs`, `src/sim/multiplayer.rs`, `src/render/hud.rs`)**:
   - Non-overlap & pixel-accurate hit-testing across `1280x720`, `1920x1080`, `2560x1440`, and `3024x1964` for `IntermissionLayout`, `OnlinePauseLayout`, and online `RespawnLayout` (with and without killer card).
   - Pure uppercase ASCII (`32..=95`) verification across all new HUD overlays.
   - Client simulation tests covering intermission map edits, ready toggle, `MatchReset` map rebuild, mid-match Pause & Respawn side switch, and `Aegis <-> Infiltrator` class remap.
4. **Visual QA (`1920x1080` Metal PNG Captures)**:
   - `01_online_intermission_menu.png`
   - `02_online_pause_side_switch.png`
   - `03_online_respawn_side_switch.png`
5. **Cloud Run Rollout**:
   - Keep live Cloud Run untouched during PR review; redeploy immediately on merge via `./scripts/deploy_gcp.sh`.
