# PRD 048: Native macOS Google Cloud Multiplayer Client, Smooth Remote Player/Vehicle Sync, Online Lobby & Live Cloud Run Verification

## 1. Objective

Connect **ORBITAL FRONT** on macOS directly to the live **Google Cloud Run** authoritative multiplayer server (`orbital-front-mp`, `us-east1`, merged in PR #54 / PRD 047) using a **zero-bloat native macOS `NSURLSessionWebSocketTask` + `NSURLSessionDataTask`** transport (plus a pure-Rust RFC 6455 `ws://` / `http://` client for local dev and automated multi-client tests), complete with:

- Non-blocking background networking so the Metal renderer continues running smoothly at `200+ FPS` with zero I/O stalls.
- Smooth `20 Hz` remote player & vehicle replication (`~80 ms` interpolation buffer, bounded `120 ms` velocity extrapolation, shortest-angle yaw interpolation) rendered through existing instanced meshes (articulated troopers with jetpack plumes, optical camo shimmer & forearm riot shields, faction starfighters with engine trails, and faction hover tanks).
- Authoritative combat, Command Post, ticket, kill feed, tactical radio callout (`[B]`), floating callsign nametags, and rematch synchronization.
- A full **Online Multiplayer Lobby (`GamePhase::Lobby`)** reachable from `[P] ONLINE` on the Title screen (or CLI flags `--server`, `--room`, `--name`, `--multiplayer`, `--mp-no-bots`) supporting Quick Play, Host Room (`POST /rooms`), interactive typed Room Code join, and a clickable Live Room Browser (`GET /rooms`).
- Live **2-client native macOS `wss://` E2E verification** directly against Google Cloud Run plus `1920x1080` Metal visual QA captures.

## 2. Live Cloud Run Endpoints

- WebSocket (`wss://`): `wss://orbital-front-mp-124864086606.us-east1.run.app` (`net::DEFAULT_SERVER_URL`)
- Lobby REST (`https://`): `https://orbital-front-mp-124864086606.us-east1.run.app` (`net::DEFAULT_HTTP_URL`)

## 3. Guardrails & Budgets

- **Zero Bloated Crates**: Never add `tokio`, `reqwest`, `tungstenite`, `rustls`, `openssl`, or `serde` to root `Cargo.toml`.
- **Curated Native macOS Dependencies Only**:
  - Enable `objc2-foundation` features `"NSURL"`, `"NSURLRequest"`, `"NSURLSession"`, `"NSData"`, `"NSOperation"`, `"block2"`.
  - Add `block2 = "0.6"` under `[target.'cfg(target_os = "macos")'.dependencies]` and add `block2` to `ALLOWED` in `.github/workflows/ci.yml`.
- **Binary Size Budget**: Bump CI release binary budget cleanly from `960 KiB` (`983040` B) to `1088 KiB` (`1114112` B), keeping cold lobby/connect/JSON/WS paths `#[inline(never)]` so the stripped release binary stays well under budget (~1 MiB).
- **Strict Code Quality Invariants**:
  - `0` raw `objc_msgSend` calls in `src/`.
  - `0` exported `core::num::flt2dec` symbols in the release binary (no float formatting anywhere in production code).
  - Zero per-frame hot-loop heap allocations during `Playing`.
  - Pure uppercase ASCII (`32..=95`) for all HUD, Lobby, nametag, scoreboard, callsign, and feed strings.
  - `diff -u src/net/protocol.rs server/src/protocol.rs` remains empty (protocol v1 untouched).
- **Zero-Overhead Solo Play**: Offline single-player behavior, physics, HUD, Pause Menu, and frame timing remain 100% unchanged when `MultiplayerSession` is inactive.

## 4. Dual Non-Blocking Transport (`src/net/`)

```
┌──────────────────────────────┐        std::sync::mpsc         ┌────────────────────────────────────────┐
│ Simulation (60 Hz) + Metal   │ ─────── Outbound / Cmd ──────► │ NetClient (Non-Blocking Transport)     │
│ Never blocks on socket I/O   │ ◄────── NetEvent / Lobby ───── │  ├─ ws:// & http:// : ws_plain.rs      │
└──────────────────────────────┘                                │  │   Pure-Rust TcpStream + RFC 6455    │
                                                                │  └─ wss:// & https:// : ws_macos.rs    │
                                                                │      Native NSURLSessionWebSocketTask  │
                                                                │      & NSURLSessionDataTask (block2)   │
                                                                └────────────────────────────────────────┘
```

### 4.1 Modules
- `src/net/mod.rs`: Re-exports `protocol`, `transport`, `ws_plain`, `ws_macos` (`#[cfg(target_os = "macos")]`), plus `DEFAULT_SERVER_URL`, `DEFAULT_HTTP_URL`, URL normalization helpers (`ws_to_http_url`, `http_to_ws_url`, `build_ws_room_url`).
- `src/net/transport.rs`:
  - `ConnectionState::{Disconnected, Connecting, Connected, Error([u8; 48])}`.
  - `ServerHealth { ok: bool, version: u8, rooms: u16, players: u16, rtt_ms: u16 }`.
  - `RoomSummary { code: [u8; 6], seed: u32, biome: u8, archetype: u8, density: u8, map_size: u8, weather: u8, players: u8, max_players: u8, vanguard_tickets: u16, dominion_tickets: u16, match_phase: u8 }`.
  - `RoomCreateParams { seed: u32, biome: u8, archetype: u8, density: u8, map_size: u8, weather: u8 }`.
  - `RoomCreated { code: [u8; 6], seed: u32, ws_path: String }`.
  - `LobbyEvent::{Health(Result<ServerHealth, [u8; 48]>), Rooms(Result<Vec<RoomSummary>, [u8; 48]>), RoomCreated(Result<RoomCreated, [u8; 48]>)}`.
  - `NetEvent::{Connected, Message(ServerMsg), Disconnected([u8; 48])}`.
  - Zero-dep flat JSON parser (~60 lines, panic-free, no `serde_json`) for `/health`, `GET /rooms`, and `POST /rooms`.
  - `NetClient`:
    - Async non-blocking REST calls: `fetch_health(http_url)`, `fetch_rooms(http_url)`, `create_room(http_url, RoomCreateParams)`.
    - Non-blocking WebSocket session: `connect(ws_url, join_msg)`, `send(ClientMsg)`, `disconnect()`, `poll_events()`, `poll_lobby_events()`, `state()`, `ping_ms()`.
    - Periodic `ClientMsg::Ping` every `2.0 s` to maintain live `ping_ms` RTT and detect drops cleanly.
- `src/net/ws_plain.rs`:
  - Pure-Rust `std::net::TcpStream` (`TCP_NODELAY`) HTTP/1.1 client for `http://` REST calls and RFC 6455 WebSocket client for `ws://` (client-masked C2S binary frames, unmasked S2C binary frames, fragmented message reassembly, Ping -> Pong reply, Close handshake).
  - Enables fast local development (`--server ws://127.0.0.1:8080`) and deterministic offline/CI multi-client E2E tests.
- `src/net/ws_macos.rs` (`#[cfg(target_os = "macos")]`):
  - Native Apple `NSURLSession` using typed `objc2-foundation` + `block2::RcBlock`:
    - `https://` REST queries via `NSURLSession::dataTaskWithRequest_completionHandler`.
    - `wss://` binary WebSocket via `NSURLSession::webSocketTaskWithURL`, `NSURLSessionWebSocketMessage::initWithData`, `sendMessage_completionHandler`, chained `receiveMessageWithCompletionHandler`, `sendPingWithPongReceiveHandler`, and `cancelWithCloseCode_reason`.
  - Handles TLS 1.3, ALPN/HTTP/1.1 WebSocket upgrade, system trust store, proxies, and Cloud Run Envoy compatibility natively with negligible binary footprint.

## 5. Multiplayer Simulation, Interpolation & Remote Rendering (`src/sim/multiplayer.rs`)

### 5.1 Session Lifecycle & Deterministic World Sync
- `MultiplayerSession` lives inside `Simulation` (completely dormant in Solo play, preserved cleanly across `rebuild_map` when online).
- On `ServerMsg::Welcome`:
  - Stores `local_player_id`, `room_code`, `assigned_faction`, `tick_rate_hz`, and room map parameters (`seed`, `biome`, `archetype`, `density`, `map_size`, `weather`).
  - Rebuilds the deterministic `World` with `MapOverrides` matching the server's exact room settings (including `player_faction` and `cp_count` derived from `map_size`: Small=4, Medium=5, Large=7) and increments `map_generation_rev` so Metal hot-swaps terrain meshes immediately.
  - Enters `GamePhase::Playing` and spawns the local player on their assigned faction's frontline CP.
  - Supports `--mp-no-bots` (`mp_no_bots: bool`) to optionally suppress local AI ground/air bots for pure human PvP, while keeping local battlefield bots active by default for rich matches with 1–2 humans.

### 5.2 Outbound Synchronization (`20 Hz` + Immediate Combat Events)
- `PlayerState` at `20 Hz` (`50 ms` cadence): active world `pos`, `vel`, `yaw`, `pitch`, `state_flags` (`STATE_ALIVE`, `STATE_JETPACK`, `STATE_CLOAKED`, `STATE_RIOT_SHIELD`, `STATE_FIRING`, `STATE_SPRINTING`, `STATE_CROUCH_OR_DASH`), `class_id`, `hp`, `shield`, `vehicle_kind` (`VEHICLE_FOOT` / `VEHICLE_STARFIGHTER` / `VEHICLE_HOVER_TANK`), and quantized `anim_phase`.
- `FireEvent`: emitted immediately when local player fires infantry primary/secondary, starfighter laser/missile, or hover tank cannon/coax.
- `DamageClaim`: when local player projectiles or splash explosions intersect a remote enemy human's hitbox (infantry capsule + headshot sphere, starfighter hull sphere, or hover tank hull box), emits `ClientMsg::DamageClaim` to the authoritative server instead of mutating remote HP locally.
- `CpAction`: sent at `20 Hz` while the local player is alive inside a Command Post capture zone.
- `RespawnReq`: emitted when the local player deploys from `GamePhase::Respawn`.
- `ChatPing`: bound to conflict-free key **`[B]`** during online `GamePhase::Playing` (since `[V]` is already bound to 1st/3rd person camera toggle); cycles & broadcasts the 5 protocol presets (`ATTACK OBJECTIVE`, `DEFEND BASE`, `NEED BACKUP`, `INCOMING AIR`, `GOOD GAME`).

### 5.3 Inbound `20 Hz` Snapshot Interpolation & Rendering
- Each remote player maintains a fixed-size ring buffer of the latest snapshots (`4` samples with local arrival timestamps) with an `80 ms` (`0.080 s`) render interpolation delay:
  - Interpolates `pos`, `vel`, `pitch`, and shortest-angle `yaw` between bracketing snapshots.
  - Performs bounded linear velocity extrapolation up to `120 ms` (`0.120 s`) when a packet arrives late, smoothly clamping beyond `120 ms` to prevent rubber-band runaway.
- **Zero-New-Shader Remote Rendering**:
  - `VEHICLE_FOOT`: constructs a transient `Trooper` pose and calls `emit_trooper_instances` directly — full faction/class armor, articulated stride limbs, muzzle flash (`STATE_FIRING`), twin cyan jetpack plumes (`STATE_JETPACK`), additive stealth shimmer (`STATE_CLOAKED`), and forearm riot shield (`STATE_RIOT_SHIELD`).
  - `VEHICLE_STARFIGHTER`: renders `MeshId::VanguardFighter` / `MeshId::DominionFighter` oriented by `(yaw, pitch)` with glowing faction thruster trails.
  - `VEHICLE_HOVER_TANK`: constructs a transient `HoverTank` pose oriented by `yaw` and calls `emit_hover_tank_instances` for full turret/repulsor fidelity.
- **Floating Callsign Nametags**:
  - Projected into `HudState::mp_nametags` (fixed `[u8; 16]` callsign, zero per-frame `String` allocation).
  - Cyan callsign pill for allied humans; red/orange callsign pill + compact HP bar for hostile humans.
  - Respects enemy `STATE_CLOAKED` beyond `8.0 m`.
- **Authoritative Combat & Match Sync**:
  - `RemoteFire`: spawns a visual remote projectile + spatialized weapon audio at `(origin, dir)` without applying unauthorized local damage.
  - `HitConfirm`:
    - If `attacker_id == local_player_id`: triggers hit marker, rising `hit_confirm_pitch` audio, and `HapticCue::HitConfirm` (or `KillConfirm` on kill).
    - If `victim_id == local_player_id`: applies server-authoritative `new_hp` / `new_shield`, directional damage flash, `HapticCue::ShieldBreak` / `HeavyDamage`, and transitions to `GamePhase::Respawn` if `killed`.
  - `KillEvent`: appends `KILLER -> VICTIM` (or `[HS]`) with real callsigns to `kill_feed`; awards `+150` score popup & kill marker if `killer_id == local_player_id`.
  - `PlayerJoined` / `PlayerLeft` / `TacticalPing`: appends uppercase ASCII entries to `kill_feed` (`CALLSIGN JOINED`, `CALLSIGN LEFT`, `CALLSIGN: ATTACK OBJECTIVE`).
  - `WorldSnapshot`: synchronizes authoritative `vanguard_tickets`, `dominion_tickets`, CP `owner`/`progress`/`contested`, `match_phase` (`Victory`/`Defeat`), and updates remote & local player K/D/ping roster entries.
  - `MatchReset`: notifies via kill feed and rebuilds world cleanly with `new_seed`.

## 6. Online Lobby UI, Room-Code Typing, MP HUD & CLI

### 6.1 CLI Flags (`src/observability.rs`, `src/main.rs`)
- `--server <url>`: WebSocket or HTTP server URL (defaults to `net::DEFAULT_SERVER_URL`).
- `--room <CODE>`: Auto-connect and join room `<CODE>` (or `QUICK`) on launch.
- `--name <CALLSIGN>`: Player callsign (sanitized uppercase ASCII `<= 16` chars; defaults to `$USER` sanitized or `PILOT-XXXX`).
- `--multiplayer`: Auto-connect to `QUICK` on launch.
- `--mp-no-bots`: Suppress local AI bots during multiplayer matches for pure human PvP.

### 6.2 Keyboard Text Input (`src/types.rs`, `src/platform/macos.rs`)
- Extend `InputState` with zero-alloc fixed-size text fields:
  - `typed_chars: [u8; 8]`
  - `typed_len: u8`
  - `backspace_pressed: bool`
- Populated from `NSEvent::characters()` in `macos.rs` (filtering strictly to uppercase ASCII `A..=Z`, `0..=9`, `-`, `_`, plus virtual keycode `51` for Backspace) and cleared on `InputState::begin_frame()`.

### 6.3 UI Layouts (`src/types.rs`, `src/render/hud.rs`)
- **Title Screen (`GamePhase::Title`)**:
  - Adds `[P] ONLINE` to the top control bar (`y = 108`) AND a symmetric clickable **`[P] ONLINE`** action card in the top-right (`x = vw - 224, y = 14, w = 208, h = 34`, mirroring the top-left `SIDE:` chip) with zero overlap against the centered `[ENTER / CLICK] DEPLOY TO BATTLE` CTA.
- **Online Multiplayer Lobby (`GamePhase::Lobby`)**:
  - Shared pure-math `LobbyLayout` (`840x500` centered modal):
    - Header: `ONLINE MULTIPLAYER LOBBY` + live Cloud Run health badge (`GOOGLE CLOUD // ONLINE // XX MS` / `CONNECTING...` / error).
    - Identity strip: `CALLSIGN: <NAME>`, clickable `[F] SIDE: AUTO / VANGUARD / DOMINION`, and active host map summary.
    - Left action column: **`[1] QUICK PLAY`**, **`[2] HOST ROOM`**, **`[3] JOIN CODE`** (interactive 4–6 char input box + `[ENTER]` / `JOIN`), and **`[ESC] BACK TO SOLO`**.
    - Right room browser: **`LIVE ROOMS`** + **`[R] REFRESH`** + up to 8 clickable rows (`CODE | BIOME | MODE | PLY | TICKETS`).
- **In-Match Multiplayer HUD (`GamePhase::Playing` when online)**:
  - Compact top-left online status chip (`ONLINE // ROOM XXXX // NP // XXMS`) positioned cleanly at `y = 38` when unlocked (`y = 14` when cursor locked, `y = 168` when telemetry is open) — zero overlap with `[CLICK] LOCK` or top Conquest bar.
  - Floating callsign nametags over visible remote human players.
  - Conflict-free `[B]` tactical radio callout prompt.
- **Online Pause Menu (`GamePhase::Paused` when online)**:
  - Solo Pause Menu stays 100% unchanged (`PauseMenuLayout`).
  - Online Pause Menu (`OnlinePauseLayout`) displays `ROOM CODE: XXXX`, `[ESC / P] RESUME`, `[H] HAPTICS`, **`[L] LEAVE MATCH`** (disconnects cleanly back to Title), and the live human **Player Roster** (`CALLSIGN | SIDE | K/D | PING`).

## 7. Verification Plan

1. **Automated Unit & Local Multi-Client E2E Tests (`cargo test`)**:
   - Zero-dep JSON lobby parser tests (`/health`, `/rooms`, `POST /rooms`, malformed/empty inputs).
   - `ws://` RFC 6455 client framing & handshake tests.
   - Snapshot interpolation (`80 ms` buffer), bounded extrapolation (`<= 120 ms`), and shortest-angle yaw wraparound tests.
   - Remote player hitbox & `DamageClaim` emission tests (foot + headshot, starfighter, hover tank) and remote visual instance tests.
   - HUD/Lobby/Online-Pause pure uppercase ASCII & non-overlap layout tests across `1280x720`, `1920x1080`, and Retina resolutions.
   - Local 2-client `ws://` E2E test spawning a local server listener on `127.0.0.1:0` and driving two `NetClient` instances through `Welcome`, `PlayerState` -> `WorldSnapshot`, `FireEvent` -> `RemoteFire`, `DamageClaim` -> `HitConfirm` + `KillEvent`, `CpAction`, and clean disconnect.
2. **Live Google Cloud Run Native macOS `wss://` 2-Client E2E Test**:
   - `#[ignore]` opt-in test `live_gcp_cloud_run_two_client_wss_e2e` using the real native macOS `NetClient` (`NSURLSessionWebSocketTask` + `NSURLSessionDataTask`) against `wss://orbital-front-mp-124864086606.us-east1.run.app`, verifying live `/health`, `POST /rooms`, `GET /rooms`, dual `wss://` join, RTT (`Ping`/`Pong`), `PlayerState`, `RemoteFire`, `DamageClaim` -> `KillEvent`, `CpAction`, and clean disconnect.
3. **Visual QA (`1920x1080` Metal Captures)**:
   - `01_title_with_online.png`: Title screen with `[P] ONLINE`.
   - `02_online_lobby.png`: Online Multiplayer Lobby with live Cloud Run status, controls, and active room rows.
   - `03_mp_combat_nametags.png`: In-match multiplayer combat with remote human troopers/vehicles, floating callsign nametags, `ONLINE // ROOM ...` badge, and callsign kill feed.
   - `04_mp_pause_scoreboard.png`: Online Pause Menu with Room Code, `[L] LEAVE MATCH`, and human player roster.
4. **CI & Release Gate**:
   - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `diff -u src/net/protocol.rs server/src/protocol.rs`, `cargo build --release` (`< 1088 KiB`, `0` `objc_msgSend`, `0` `flt2dec`).
