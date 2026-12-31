# PRD 047: Google Cloud Run Authoritative Multiplayer Server & Binary Wire Protocol

## 1. Objective

Deliver a real, playable **Google Cloud Multiplayer MVP** for **ORBITAL FRONT** built around a standalone, zero-dependency pure-Rust authoritative server (`server/`) deployed live on **Google Cloud Run** (`orbital-front-mp`, `us-east1`), paired with a compact, byte-identical binary wire protocol shared between the client (`src/net/protocol.rs`) and server (`server/src/protocol.rs`).

This PRD covers the wire protocol, authoritative server, Cloud Run container/deployment pipeline, live TLS E2E verification, and CI enforcement. Client transport and multiplayer UI integration follow in the next PR against the live deployed endpoint.

## 2. Guardrails & Budgets

- **Zero External Crates in `server/`**: Pure Rust `std` only (`edition = "2024"`, zero entries under `[dependencies]` in `server/Cargo.toml`). Compiles in under 2 seconds, yields a tiny stripped Linux binary, and achieves sub-100ms Cloud Run cold starts.
- **Zero New Crates in Root `Cargo.toml`**: Root crate only adds `src/net/mod.rs` and `src/net/protocol.rs` (wired as `pub mod net;` in `src/main.rs`). Existing curated dependency check in CI stays strictly unchanged.
- **Root Client Budgets Preserved**: Stripped release binary `< 960 KiB`, `0` raw `objc_msgSend`, `0` exported `flt2dec` symbols, and pure uppercase ASCII (`32..=95`) for all wire callsigns, room codes, tactical chat presets, and error messages.
- **Byte-Identical Shared Protocol**: `src/net/protocol.rs` and `server/src/protocol.rs` are kept strictly identical, enforced in CI via `diff -u src/net/protocol.rs server/src/protocol.rs`.
- **Cost & Zero-Idle Cloud Run Profile**: `min-instances = 0` (`$0/mo` idle), `max-instances = 1` (single shared in-memory room broker without external Redis/database overhead), `concurrency = 100`, `timeout = 3600s`, `cpu = 1`, `memory = 512Mi`, `--session-affinity`, TLS termination handled automatically by Cloud Run Envoy (`https://` / `wss://`).

## 3. Cloud Run Architecture

```
┌─────────────────────────────┐         HTTPS REST (/health, /rooms)          ┌──────────────────────────────────┐
│  Orbital Front Client(s)    │ ────────────────────────────────────────────► │  Google Cloud Run (Envoy TLS)    │
│  (macOS / Test Harness)     │ ◄────────── WSS Binary RFC 6455 ────────────► │  orbital-front-mp (us-east1)     │
└─────────────────────────────┘           (/ws?room=XXXX or QUICK)            │  min=0, max=1, timeout=3600s     │
                                                                              └────────────────┬─────────────────┘
                                                                                               │ HTTP/1.1 + WS (:8080)
                                                                              ┌────────────────▼─────────────────┐
                                                                              │  orbital-front-server (Rust std) │
                                                                              │  - HTTP/1.1 Lobby Router         │
                                                                              │  - RFC 6455 WS Upgrade + Framing │
                                                                              │  - 20 Hz Authoritative Broker    │
                                                                              │  - In-Memory Rooms (<= 16/room)  │
                                                                              └──────────────────────────────────┘
```

### 3.1 HTTP/1.1 Lobby & Upgrade Endpoints (`server/src/http.rs`)

Bound to `0.0.0.0:$PORT` (default `8080`):

- `GET /health`: Returns `200 OK` JSON with `status`, `version`, `rooms`, `players`, and `uptime_sec`.
- `GET /rooms`: Returns `200 OK` JSON listing active rooms (`code`, `players`, `max_players`, `seed`, `biome`, `archetype`, `density`, `map_size`, `weather`, `vanguard_tickets`, `dominion_tickets`, `match_phase`).
- `POST /rooms`: Creates a room accepting optional query parameters or simple flat JSON fields (`seed`, `biome`, `archetype`, `density`, `size`/`map_size`, `weather`, `code`). Generates a 4-character unambiguous uppercase room code when omitted and returns `201 Created` JSON including `code` and `ws_path` (`/ws?room=<code>`).
- `GET /ws?room=<CODE|QUICK>`: Upgrades the TCP stream (`TCP_NODELAY`) to RFC 6455 WebSocket (`101 Switching Protocols`). Passing `room=QUICK` (or omitting `room`) auto-joins the fullest open room (`< 16` players) or creates a new one automatically.

### 3.2 RFC 6455 WebSocket Engine (`server/src/ws.rs`)

- Pure-Rust **SHA-1** + **Base64** implementation computing `Sec-WebSocket-Accept` from `Sec-WebSocket-Key`.
- Case-insensitive HTTP header lookup and case-insensitive `Connection: ... upgrade ...` token matching for seamless compatibility behind Cloud Run's Envoy proxy.
- Strict RFC 6455 framing: masked client-to-server frames, unmasked server-to-client frames, 7-bit / 16-bit / 64-bit payload lengths, fragmented message reassembly, control frame interleaving (`Ping`, `Pong`, `Close`), and bounded frame/message size guards (`<= 8192` bytes).
- Dedicated bounded per-client outbound channel so a stalled client cannot block the broker or grow server memory unboundedly.

## 4. Wire Protocol v1 (`src/net/protocol.rs` == `server/src/protocol.rs`)

Every WebSocket binary message uses little-endian encoding with a 2-byte header `[version: u8][tag: u8]` and strict bounds checking (`PROTOCOL_VERSION = 1`, `MAX_PACKET_BYTES = 4096`). Decoders reject truncated payloads, trailing garbage bytes, out-of-range counts, invalid booleans, and non-finite `f32` values (`NaN`/`Inf`) without ever panicking.

### 4.1 Constants & ASCII Helpers

- `state_flags` bitmask (`u16`):
  - `STATE_ALIVE = 1 << 0`
  - `STATE_JETPACK = 1 << 1`
  - `STATE_CLOAKED = 1 << 2`
  - `STATE_RIOT_SHIELD = 1 << 3`
  - `STATE_FIRING = 1 << 4`
  - `STATE_SPRINTING = 1 << 5`
  - `STATE_CROUCH_OR_DASH = 1 << 6`
- `vehicle_kind`: `0 = Foot`, `1 = Starfighter`, `2 = HoverTank`.
- `faction` / `faction_pref`: `0 = Vanguard`, `1 = Dominion`, `2 = Auto` (in `Join`) / `Neutral` (on CPs).
- `ChatPing` presets (`0..=4`): `ATTACK OBJECTIVE`, `DEFEND BASE`, `NEED BACKUP`, `INCOMING AIR`, `GOOD GAME`.
- `encode_ascii_fixed<const N: usize>(&str) -> [u8; N]` and `decode_ascii_str(&[u8]) -> String` guarantee pure uppercase ASCII (`32..=95`), zero-padded inside fixed byte arrays.

### 4.2 Client-to-Server Messages (`ClientMsg`)

| Tag | Variant | Payload Fields |
|---|---|---|
| `1` | `Join` | `callsign: [u8; 16]`, `room_code: [u8; 6]`, `faction_pref: u8`, `class_id: u8` |
| `2` | `PlayerState` | `seq: u32`, `pos: [f32; 3]`, `vel: [f32; 3]`, `yaw: f32`, `pitch: f32`, `state_flags: u16`, `class_id: u8`, `hp: u16`, `shield: u16`, `vehicle_kind: u8`, `anim_phase: u8` |
| `3` | `FireEvent` | `seq: u32`, `origin: [f32; 3]`, `dir: [f32; 3]`, `weapon_kind: u8`, `faction: u8`, `speed: f32`, `damage: f32` |
| `4` | `DamageClaim` | `target_player_id: u16`, `damage: u16`, `headshot: bool`, `weapon_kind: u8` |
| `5` | `CpAction` | `cp_index: u8`, `faction: u8`, `delta: f32` |
| `6` | `RespawnReq` | `cp_index: u8`, `class_id: u8`, `faction: u8` |
| `7` | `ChatPing` | `preset_id: u8` |
| `8` | `Ping` | `client_time_ms: u32` |

### 4.3 Server-to-Client Messages (`ServerMsg`)

| Tag | Variant | Payload Fields |
|---|---|---|
| `1` | `Welcome` | `player_id: u16`, `room_code: [u8; 6]`, `seed: u32`, `biome: u8`, `archetype: u8`, `density: u8`, `map_size: u8`, `weather: u8`, `assigned_faction: u8`, `tick_rate_hz: u8`, `server_time_ms: u32` |
| `2` | `WorldSnapshot` | `tick: u32`, `vanguard_tickets: u16`, `dominion_tickets: u16`, `match_phase: u8`, `cp_count: u8`, `cps: [CpSnap; 9]`, `players: Vec<RemotePlayerSnap>` |
| `3` | `RemoteFire` | `shooter_id: u16`, `origin: [f32; 3]`, `dir: [f32; 3]`, `weapon_kind: u8`, `faction: u8`, `speed: f32`, `damage: f32` |
| `4` | `HitConfirm` | `attacker_id: u16`, `victim_id: u16`, `new_hp: u16`, `new_shield: u16`, `killed: bool`, `headshot: bool` |
| `5` | `KillEvent` | `killer_id: u16`, `killer_name: [u8; 16]`, `victim_id: u16`, `victim_name: [u8; 16]`, `killer_faction: u8`, `victim_faction: u8`, `headshot: bool` |
| `6` | `PlayerJoined` | `player_id: u16`, `callsign: [u8; 16]`, `faction: u8` |
| `7` | `PlayerLeft` | `player_id: u16`, `callsign: [u8; 16]`, `faction: u8` |
| `8` | `TacticalPing` | `sender_id: u16`, `sender_name: [u8; 16]`, `faction: u8`, `preset_id: u8` |
| `9` | `Pong` | `client_time_ms: u32`, `server_time_ms: u32` |
| `10` | `MatchReset` | `new_seed: u32`, `winner_faction: u8` |
| `11` | `Error` | `code: u8`, `message: [u8; 48]` |

`CpSnap` encodes `progress: u8` in `0..=200` (`0` = `-1.0` full Dominion, `100` = `0.0` Neutral, `200` = `+1.0` full Vanguard).

## 5. Authoritative 20 Hz Room Simulation (`server/src/room.rs`)

- **Broker & Cadence**: Event-driven broker processes `Join`, `Ping`, `FireEvent`, `DamageClaim`, `CpAction`, `RespawnReq`, and `ChatPing` with sub-millisecond latency while stepping room simulation and broadcasting `WorldSnapshot` at `20 Hz` (`50 ms` tick). Sleeps at zero CPU when no rooms exist.
- **Teams & Vitality**: Up to `16` players per room; auto-balances `Vanguard`/`Dominion` when `faction_pref == 2` (`Auto`). Server owns `max_hp`, `max_shield`, faction multipliers (`Vanguard 1.00x HP / 1.25x Shield`, `Dominion 1.15x HP / 0.75x Shield`), shield recharge delay/rate, death, and `3.5 s` respawn timers.
- **Combat Validation**: Rejects dead attackers, friendly fire, self-damage, and non-playing phase claims. Clamps single-hit damage (`<= 80` body / `<= 120` headshot) and enforces a per-second sliding-window rate/damage cap (`20` claims/s, `320` damage/s) to block instant-kill exploits. Absorbs shields before HP, broadcasts `HitConfirm`, triggers `KillEvent`, updates kills/deaths/score (`+100` / `+125` headshot), and deducts `1` ticket from the victim's faction.
- **Command Posts & Tickets**:
  - `cp_count` scales with `map_size`: Small = `4`, Medium = `5`, Large = `7` (tickets: Small = `150`, Medium = `200`, Large = `260`).
  - CP `0` starts Vanguard (`+1.0`), CP `cp_count - 1` starts Dominion (`-1.0`), middle CPs start Neutral (`0.0`).
  - Validates and clamps `CpAction` deltas, detects contested state, flips ownership at `+-1.0` (awarding `+150` capture score), runs majority-CP ticket bleed, declares victory at `0` tickets, and triggers automatic `8 s` rematch (`MatchReset`).
- **Lifecycle & Cloud Run Resilience**:
  - Sends WebSocket `Ping` keepalive frames every `15 s` (embedding a server timestamp to track per-player `ping_ms` on `Pong`).
  - Drops idle clients after `20 s` without incoming WS activity.
  - Garbage-collects empty rooms after `5 min` while protecting newly created rooms for at least `60 s` after `POST /rooms`.

## 6. Containerization, Live Deployment & Verification Plan

1. **Docker & Deploy Script**:
   - Multi-stage `server/Dockerfile` (`rust:1-slim` builder -> `debian:bookworm-slim` non-root runtime exposing `8080`).
   - Executable `scripts/deploy_gcp.sh` deploying to `orbital-front-mp` (`us-east1`, service `orbital-front-mp`).
   - Update `src/net/mod.rs` with live `DEFAULT_SERVER_URL` (`wss://...`) and `DEFAULT_HTTP_URL` (`https://...`).
2. **Automated Unit & Localhost E2E Tests**:
   - Protocol roundtrip, ASCII sanitization, strict truncation/fuzz/NaN rejection tests in both root crate and `server/`.
   - RFC 6455 SHA-1/Base64/framing/fragmentation tests in `server/src/ws.rs`.
   - Localhost ephemeral `127.0.0.1:0` E2E tests covering `/health`, `POST /rooms`, `GET /rooms`, and 2 real TCP/WS clients executing `Welcome`, `PlayerState` -> `WorldSnapshot`, `FireEvent` -> `RemoteFire`, `DamageClaim` -> `HitConfirm` + `KillEvent` + ticket deduction, `CpAction` -> CP ownership flip, `Ping` -> `Pong`, and clean disconnect.
3. **Live Google Cloud Run E2E Verification**:
   - Verify live `GET /health`, `POST /rooms`, `GET /rooms` against `https://<live-host>`.
   - Run a 2-client TLS `wss://` verification script directly against `wss://<live-host>/ws?room=...` measuring real RTT (`Ping` -> `Pong`), state replication, `RemoteFire`, authoritative `KillEvent`, and CP capture.
4. **CI Gates (`.github/workflows/ci.yml`)**:
   - `diff -u src/net/protocol.rs server/src/protocol.rs`
   - `cargo fmt --manifest-path server/Cargo.toml --check`
   - `cargo test --manifest-path server/Cargo.toml`
   - `cargo clippy --manifest-path server/Cargo.toml --all-targets -- -D warnings`
   - Existing root crate `fmt`, `test`, `clippy`, curated deps, `0` `objc_msgSend`, `0` `flt2dec`, `< 960 KiB` binary budget.
