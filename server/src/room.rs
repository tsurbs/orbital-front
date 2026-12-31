//! Authoritative 20 Hz multiplayer room broker & simulation engine (pure Rust `std`).
//!
//! Responsibilities:
//! - Room lifecycle (`POST /rooms`, `GET /rooms`, `QUICK` auto-match, empty room GC).
//! - Up to `16` players per room with auto-balanced `Vanguard`/`Dominion` assignment.
//! - Server-authoritative vitality (HP, faction-scaled shields, shield regen, 3.5s respawn).
//! - Rate-limited & clamped `DamageClaim` validation with shield-first absorption, kills,
//!   deaths, score, and victim team ticket deduction.
//! - Authoritative Command Post capture progress (`map_size` Small=4 / Medium=5 / Large=7),
//!   ownership flips, contested detection, majority CP ticket bleed, match victory,
//!   `15 s` interactive Intermission (`RoomConfigReq` / `IntermissionReady` / `MatchReset`),
//!   and always-available mid-match & intermission side switching (`SwitchSideReq`).
//! - Cloud Run WebSocket keepalive (`Ping` every `15 s`, idle client drop after `20 s`).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::protocol::{
    CALLSIGN_LEN, ClientMsg, CpSnap, ERR_INVALID_MSG, ERR_MAP_LOCKED, ERR_NOT_JOINED,
    ERR_RATE_LIMITED, ERR_ROOM_FULL, ERR_ROOM_NOT_FOUND, ERR_TEAM_FULL, FACTION_AUTO,
    FACTION_DOMINION, FACTION_NEUTRAL, FACTION_VANGUARD, MATCH_PHASE_DOMINION_WIN,
    MATCH_PHASE_PLAYING, MATCH_PHASE_VANGUARD_WIN, MAX_CPS, PROTOCOL_VERSION, ROOM_CODE_LEN,
    RemotePlayerSnap, STATE_ALIVE, ServerMsg, VEHICLE_FOOT, decode_ascii_str, encode_ascii_fixed,
    sanitize_ascii_array,
};

pub const MAX_PLAYERS_PER_ROOM: usize = 16;
pub const TICK_RATE_HZ: u8 = 20;
pub const TICK_DT_SEC: f32 = 1.0 / (TICK_RATE_HZ as f32);

const MAX_SINGLE_BODY_DMG: u16 = 80;
const MAX_SINGLE_HEADSHOT_DMG: u16 = 120;
const MAX_DMG_CLAIMS_PER_SEC: u32 = 20;
const MAX_DMG_POINTS_PER_SEC: u32 = 320;
const MAX_CP_DELTA_PER_ACTION: f32 = 0.35;
const MAX_CP_DELTA_PER_SEC: f32 = 1.10;
const CP_CONTESTED_WINDOW_SEC: f32 = 1.0;

#[derive(Debug, Clone)]
pub enum OutboundFrame {
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

#[derive(Debug, Clone, Copy)]
pub struct BrokerConfig {
    pub tick_interval: Duration,
    pub keepalive_interval: Duration,
    pub idle_timeout: Duration,
    pub empty_room_gc: Duration,
    pub room_create_grace: Duration,
    pub respawn_sec: f32,
    pub rematch_sec: f32,
    pub side_switch_cooldown: Duration,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            tick_interval: Duration::from_millis(50),
            keepalive_interval: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(20),
            empty_room_gc: Duration::from_secs(300),
            room_create_grace: Duration::from_secs(60),
            respawn_sec: 3.5,
            rematch_sec: 15.0,
            side_switch_cooldown: Duration::from_secs(4),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RoomCreateParams {
    pub seed: Option<u32>,
    pub biome: Option<u8>,
    pub archetype: Option<u8>,
    pub density: Option<u8>,
    pub map_size: Option<u8>,
    pub weather: Option<u8>,
    pub code: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RoomSummary {
    pub code: String,
    pub players: usize,
    pub max_players: usize,
    pub seed: u32,
    pub biome: u8,
    pub archetype: u8,
    pub density: u8,
    pub map_size: u8,
    pub weather: u8,
    pub vanguard_tickets: u16,
    pub dominion_tickets: u16,
    pub match_phase: u8,
}

#[derive(Debug, Clone)]
pub struct HealthSummary {
    pub version: u8,
    pub rooms: usize,
    pub players: usize,
    pub uptime_sec: u64,
}

pub enum BrokerCmd {
    GetHealth {
        reply: SyncSender<HealthSummary>,
    },
    ListRooms {
        reply: SyncSender<Vec<RoomSummary>>,
    },
    CreateRoom {
        params: RoomCreateParams,
        reply: SyncSender<Result<RoomSummary, (u16, &'static str)>>,
    },
    RegisterConn {
        conn_id: u64,
        url_room: Option<String>,
        outbound: SyncSender<OutboundFrame>,
    },
    ClientPacket {
        conn_id: u64,
        bytes: Vec<u8>,
    },
    ClientActivity {
        conn_id: u64,
        pong_payload: Option<Vec<u8>>,
    },
    Disconnect {
        conn_id: u64,
    },
    Shutdown,
}

#[derive(Clone)]
pub struct BrokerHandle {
    tx: Sender<BrokerCmd>,
}

impl BrokerHandle {
    pub fn spawn(config: BrokerConfig) -> (Self, JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("mp-broker".to_string())
            .spawn(move || run_broker_loop(rx, config))
            .expect("spawn mp-broker thread");
        (Self { tx }, handle)
    }

    pub fn health(&self) -> Option<HealthSummary> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx.send(BrokerCmd::GetHealth { reply }).ok()?;
        rx.recv_timeout(Duration::from_secs(2)).ok()
    }

    pub fn list_rooms(&self) -> Option<Vec<RoomSummary>> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx.send(BrokerCmd::ListRooms { reply }).ok()?;
        rx.recv_timeout(Duration::from_secs(2)).ok()
    }

    pub fn create_room(
        &self,
        params: RoomCreateParams,
    ) -> Result<RoomSummary, (u16, &'static str)> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .send(BrokerCmd::CreateRoom { params, reply })
            .map_err(|_| (503, "BROKER UNAVAILABLE"))?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| (504, "BROKER TIMEOUT"))?
    }

    pub fn register_conn(
        &self,
        conn_id: u64,
        url_room: Option<String>,
        outbound: SyncSender<OutboundFrame>,
    ) {
        let _ = self.tx.send(BrokerCmd::RegisterConn {
            conn_id,
            url_room,
            outbound,
        });
    }

    pub fn client_packet(&self, conn_id: u64, bytes: Vec<u8>) {
        let _ = self.tx.send(BrokerCmd::ClientPacket { conn_id, bytes });
    }

    pub fn client_activity(&self, conn_id: u64, pong_payload: Option<Vec<u8>>) {
        let _ = self.tx.send(BrokerCmd::ClientActivity {
            conn_id,
            pong_payload,
        });
    }

    pub fn disconnect(&self, conn_id: u64) {
        let _ = self.tx.send(BrokerCmd::Disconnect { conn_id });
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(BrokerCmd::Shutdown);
    }
}

fn run_broker_loop(rx: Receiver<BrokerCmd>, config: BrokerConfig) {
    let mut broker = BrokerState::new(config);
    let mut next_tick = Instant::now() + config.tick_interval;

    loop {
        let now = Instant::now();
        let active = !broker.rooms.is_empty() || !broker.conns.is_empty();

        let cmd = if !active {
            match rx.recv() {
                Ok(c) => {
                    next_tick = Instant::now() + config.tick_interval;
                    Some(c)
                }
                Err(_) => break,
            }
        } else if now >= next_tick {
            None
        } else {
            match rx.recv_timeout(next_tick.saturating_duration_since(now)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };

        if let Some(c) = cmd {
            if matches!(c, BrokerCmd::Shutdown) {
                break;
            }
            broker.handle_cmd(c, Instant::now());
            // Drain any immediately queued commands without waiting for next tick
            while let Ok(extra) = rx.try_recv() {
                if matches!(extra, BrokerCmd::Shutdown) {
                    return;
                }
                broker.handle_cmd(extra, Instant::now());
            }
        }

        let tick_now = Instant::now();
        if (!broker.rooms.is_empty() || !broker.conns.is_empty()) && tick_now >= next_tick {
            broker.tick(tick_now);
            next_tick += config.tick_interval;
            if next_tick + config.tick_interval < tick_now {
                next_tick = tick_now + config.tick_interval;
            }
        }
    }
}

struct ConnSession {
    url_room: Option<String>,
    room_code: Option<String>,
    player_id: Option<u16>,
    outbound: SyncSender<OutboundFrame>,
    last_activity: Instant,
    last_keepalive_sent: Instant,
}

#[derive(Debug, Clone, Copy)]
struct CpState {
    owner: u8,
    /// `-1.0` = full Dominion, `0.0` = Neutral, `+1.0` = full Vanguard.
    progress: f32,
    contested: bool,
    last_van_push_sec: f32,
    last_dom_push_sec: f32,
}

impl Default for CpState {
    fn default() -> Self {
        Self {
            owner: FACTION_NEUTRAL,
            progress: 0.0,
            contested: false,
            last_van_push_sec: -10.0,
            last_dom_push_sec: -10.0,
        }
    }
}

struct RoomPlayer {
    conn_id: u64,
    player_id: u16,
    callsign: [u8; CALLSIGN_LEN],
    faction: u8,
    class_id: u8,
    pos: [f32; 3],
    vel: [f32; 3],
    yaw: f32,
    pitch: f32,
    state_flags: u16,
    vehicle_kind: u8,
    anim_phase: u8,
    alive: bool,
    hp: f32,
    max_hp: f32,
    shield: f32,
    max_shield: f32,
    time_since_damage: f32,
    respawn_timer: f32,
    pending_respawn: Option<(u8, u8)>,
    kills: u16,
    deaths: u16,
    score: u32,
    ping_ms: u16,
    has_state_seq: bool,
    last_state_seq: u32,
    dmg_window_start: Instant,
    dmg_claims_in_window: u32,
    dmg_points_in_window: u32,
    cp_window_start: Instant,
    cp_delta_in_window: f32,
    last_chat_ping: Option<Instant>,
    has_spawned: bool,
    intermission_ready: bool,
    last_side_switch: Option<Instant>,
}

impl RoomPlayer {
    fn new(
        conn_id: u64,
        player_id: u16,
        callsign: [u8; CALLSIGN_LEN],
        faction: u8,
        class_id: u8,
        now: Instant,
    ) -> Self {
        let clamped_class = class_id.min(6);
        let (max_hp, max_shield) = class_vitality(clamped_class, faction);
        Self {
            conn_id,
            player_id,
            callsign,
            faction,
            class_id: clamped_class,
            pos: [0.0; 3],
            vel: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            state_flags: STATE_ALIVE,
            vehicle_kind: VEHICLE_FOOT,
            anim_phase: 0,
            alive: true,
            hp: max_hp,
            max_hp,
            shield: max_shield,
            max_shield,
            time_since_damage: 0.0,
            respawn_timer: 0.0,
            pending_respawn: None,
            kills: 0,
            deaths: 0,
            score: 0,
            ping_ms: 0,
            has_state_seq: false,
            last_state_seq: 0,
            dmg_window_start: now,
            dmg_claims_in_window: 0,
            dmg_points_in_window: 0,
            cp_window_start: now,
            cp_delta_in_window: 0.0,
            last_chat_ping: None,
            has_spawned: false,
            intermission_ready: false,
            last_side_switch: None,
        }
    }

    fn apply_class_and_respawn(&mut self, class_id: u8) {
        self.class_id = class_id.min(6);
        let (max_hp, max_shield) = class_vitality(self.class_id, self.faction);
        self.max_hp = max_hp;
        self.max_shield = max_shield;
        self.hp = max_hp;
        self.shield = max_shield;
        self.alive = true;
        self.respawn_timer = 0.0;
        self.time_since_damage = 0.0;
        self.pending_respawn = None;
        self.vehicle_kind = VEHICLE_FOOT;
        self.state_flags |= STATE_ALIVE;
    }

    fn to_snap(&self) -> RemotePlayerSnap {
        let flags = if self.alive {
            self.state_flags | STATE_ALIVE
        } else {
            self.state_flags & !STATE_ALIVE
        };
        RemotePlayerSnap {
            player_id: self.player_id,
            callsign: self.callsign,
            faction: self.faction,
            class_id: self.class_id,
            pos: self.pos,
            vel: self.vel,
            yaw: self.yaw,
            pitch: self.pitch,
            state_flags: flags,
            hp: self.hp.ceil().clamp(0.0, u16::MAX as f32) as u16,
            max_hp: self.max_hp.round().clamp(1.0, u16::MAX as f32) as u16,
            shield: self.shield.ceil().clamp(0.0, u16::MAX as f32) as u16,
            max_shield: self.max_shield.round().clamp(0.0, u16::MAX as f32) as u16,
            vehicle_kind: self.vehicle_kind,
            anim_phase: self.anim_phase,
            kills: self.kills,
            deaths: self.deaths,
            score: self.score,
            ping_ms: self.ping_ms,
        }
    }
}

struct Room {
    code: String,
    code_wire: [u8; ROOM_CODE_LEN],
    seed: u32,
    biome: u8,
    archetype: u8,
    density: u8,
    map_size: u8,
    weather: u8,
    next_seed: u32,
    next_biome: u8,
    next_archetype: u8,
    next_density: u8,
    next_map_size: u8,
    next_weather: u8,
    map_locked: bool,
    last_intermission_secs: u8,
    tick: u32,
    sim_time_sec: f32,
    starting_tickets: u16,
    vanguard_tickets: u16,
    dominion_tickets: u16,
    bleed_accum: f32,
    match_phase: u8,
    rematch_timer: f32,
    cp_count: usize,
    cps: [CpState; MAX_CPS],
    next_player_id: u16,
    players: Vec<RoomPlayer>,
    created_at: Instant,
    empty_since: Option<Instant>,
}

impl Room {
    fn sanitize_map_tuple(
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
    ) -> (u32, u8, u8, u8, u8, u8) {
        let s = seed.max(1);
        let b = biome.min(4);
        let d = density.min(2);
        let a = if d == 2 {
            archetype.min(5)
        } else {
            archetype.min(4)
        };
        let ms = map_size.min(2);
        let w = weather.min(4);
        (s, b, a, d, ms, w)
    }

    fn new(code: String, params: &RoomCreateParams, seed: u32, now: Instant) -> Self {
        let raw_density = params.density.unwrap_or(1);
        let raw_arch = params.archetype.unwrap_or(((seed >> 4) % 5) as u8);
        let (seed, biome, archetype, density, map_size, weather) = Self::sanitize_map_tuple(
            seed,
            params.biome.unwrap_or((seed % 5) as u8),
            raw_arch,
            raw_density,
            params.map_size.unwrap_or(1),
            params.weather.unwrap_or(((seed >> 8) % 5) as u8),
        );
        let (cp_count, starting_tickets) = map_size_config(map_size);
        let code_wire = encode_ascii_fixed::<ROOM_CODE_LEN>(&code);
        let mut room = Self {
            code,
            code_wire,
            seed,
            biome,
            archetype,
            density,
            map_size,
            weather,
            next_seed: seed.wrapping_add(1).max(1),
            next_biome: biome,
            next_archetype: archetype,
            next_density: density,
            next_map_size: map_size,
            next_weather: weather,
            map_locked: false,
            last_intermission_secs: 0,
            tick: 0,
            sim_time_sec: 0.0,
            starting_tickets,
            vanguard_tickets: starting_tickets,
            dominion_tickets: starting_tickets,
            bleed_accum: 0.0,
            match_phase: MATCH_PHASE_PLAYING,
            rematch_timer: 0.0,
            cp_count,
            cps: [CpState::default(); MAX_CPS],
            next_player_id: 1,
            players: Vec::with_capacity(MAX_PLAYERS_PER_ROOM),
            created_at: now,
            empty_since: Some(now),
        };
        room.reset_cps();
        room
    }

    fn spawned_player_count(&self) -> usize {
        self.players.iter().filter(|p| p.has_spawned).count()
    }

    fn ready_count(&self) -> u8 {
        self.players
            .iter()
            .filter(|p| p.intermission_ready)
            .count()
            .min(255) as u8
    }

    fn intermission_secs_u8(&self) -> u8 {
        if self.match_phase == MATCH_PHASE_PLAYING {
            0
        } else {
            self.rematch_timer.ceil().clamp(0.0, 255.0) as u8
        }
    }

    fn build_room_config_state(&self) -> ServerMsg {
        let total_players = self.players.len().min(255) as u8;
        if self.match_phase == MATCH_PHASE_PLAYING {
            ServerMsg::RoomConfigState {
                seed: self.seed,
                biome: self.biome,
                archetype: self.archetype,
                density: self.density,
                map_size: self.map_size,
                weather: self.weather,
                map_locked: self.map_locked,
                intermission_secs: 0,
                ready_count: 0,
                total_players,
            }
        } else {
            ServerMsg::RoomConfigState {
                seed: self.next_seed,
                biome: self.next_biome,
                archetype: self.next_archetype,
                density: self.next_density,
                map_size: self.next_map_size,
                weather: self.next_weather,
                map_locked: false,
                intermission_secs: self.intermission_secs_u8(),
                ready_count: self.ready_count(),
                total_players,
            }
        }
    }

    fn mark_player_spawned(&mut self, player_id: u16) -> bool {
        if self.match_phase != MATCH_PHASE_PLAYING {
            return false;
        }
        if let Some(p) = self.players.iter_mut().find(|p| p.player_id == player_id) {
            p.has_spawned = true;
        }
        if !self.map_locked && self.spawned_player_count() > 0 {
            self.map_locked = true;
            return true;
        }
        false
    }

    fn apply_pre_spawn_config(
        &mut self,
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
    ) {
        let (s, b, a, d, ms, w) =
            Self::sanitize_map_tuple(seed, biome, archetype, density, map_size, weather);
        self.seed = s;
        self.biome = b;
        self.archetype = a;
        self.density = d;
        self.map_size = ms;
        self.weather = w;
        self.next_seed = s.wrapping_add(1).max(1);
        self.next_biome = b;
        self.next_archetype = a;
        self.next_density = d;
        self.next_map_size = ms;
        self.next_weather = w;
        let (cp_count, starting_tickets) = map_size_config(ms);
        self.cp_count = cp_count;
        self.starting_tickets = starting_tickets;
        self.vanguard_tickets = starting_tickets;
        self.dominion_tickets = starting_tickets;
        self.bleed_accum = 0.0;
        self.reset_cps();
    }

    fn enter_intermission(&mut self, rematch_sec: f32) {
        self.rematch_timer = rematch_sec;
        self.map_locked = false;
        self.next_seed = self.seed.wrapping_add(1).max(1);
        self.next_biome = self.biome;
        self.next_archetype = self.archetype;
        self.next_density = self.density;
        self.next_map_size = self.map_size;
        self.next_weather = self.weather;
        self.last_intermission_secs = self.intermission_secs_u8();
        for p in &mut self.players {
            p.has_spawned = false;
            p.intermission_ready = false;
        }
    }

    fn launch_next_round(&mut self) -> ServerMsg {
        let winner_faction = if self.match_phase == MATCH_PHASE_VANGUARD_WIN {
            FACTION_VANGUARD
        } else {
            FACTION_DOMINION
        };
        let (s, b, a, d, ms, w) = Self::sanitize_map_tuple(
            self.next_seed,
            self.next_biome,
            self.next_archetype,
            self.next_density,
            self.next_map_size,
            self.next_weather,
        );
        self.seed = s;
        self.biome = b;
        self.archetype = a;
        self.density = d;
        self.map_size = ms;
        self.weather = w;
        let (cp_count, starting_tickets) = map_size_config(ms);
        self.cp_count = cp_count;
        self.starting_tickets = starting_tickets;
        self.vanguard_tickets = starting_tickets;
        self.dominion_tickets = starting_tickets;
        self.bleed_accum = 0.0;
        self.match_phase = MATCH_PHASE_PLAYING;
        self.rematch_timer = 0.0;
        self.last_intermission_secs = 0;
        self.reset_cps();
        for p in &mut self.players {
            let cls = p.class_id;
            p.kills = 0;
            p.deaths = 0;
            p.score = 0;
            p.intermission_ready = false;
            p.apply_class_and_respawn(cls);
            p.has_spawned = true;
        }
        self.map_locked = !self.players.is_empty();
        ServerMsg::MatchReset {
            new_seed: self.seed,
            biome: self.biome,
            archetype: self.archetype,
            density: self.density,
            map_size: self.map_size,
            weather: self.weather,
            winner_faction,
        }
    }

    fn reset_cps(&mut self) {
        for cp in &mut self.cps {
            *cp = CpState::default();
        }
        if self.cp_count >= 2 {
            self.cps[0].owner = FACTION_VANGUARD;
            self.cps[0].progress = 1.0;
            self.cps[self.cp_count - 1].owner = FACTION_DOMINION;
            self.cps[self.cp_count - 1].progress = -1.0;
        }
    }

    fn summary(&self) -> RoomSummary {
        RoomSummary {
            code: self.code.clone(),
            players: self.players.len(),
            max_players: MAX_PLAYERS_PER_ROOM,
            seed: self.seed,
            biome: self.biome,
            archetype: self.archetype,
            density: self.density,
            map_size: self.map_size,
            weather: self.weather,
            vanguard_tickets: self.vanguard_tickets,
            dominion_tickets: self.dominion_tickets,
            match_phase: self.match_phase,
        }
    }

    fn alloc_player_id(&mut self) -> u16 {
        loop {
            let id = self.next_player_id;
            self.next_player_id = self.next_player_id.wrapping_add(1);
            if self.next_player_id == 0 {
                self.next_player_id = 1;
            }
            if !self.players.iter().any(|p| p.player_id == id) {
                return id;
            }
        }
    }

    fn assign_faction(&self, pref: u8) -> u8 {
        let mut van = 0usize;
        let mut dom = 0usize;
        for p in &self.players {
            if p.faction == FACTION_VANGUARD {
                van += 1;
            } else {
                dom += 1;
            }
        }
        let half = MAX_PLAYERS_PER_ROOM / 2;
        match pref {
            FACTION_VANGUARD if van < half => FACTION_VANGUARD,
            FACTION_DOMINION if dom < half => FACTION_DOMINION,
            _ => {
                if van <= dom {
                    FACTION_VANGUARD
                } else {
                    FACTION_DOMINION
                }
            }
        }
    }

    fn build_snapshot(&self) -> ServerMsg {
        let mut cps = [CpSnap::default(); MAX_CPS];
        for (dst, src) in cps.iter_mut().zip(self.cps.iter()).take(self.cp_count) {
            *dst = CpSnap {
                owner: src.owner,
                progress: CpSnap::progress_from_f32(src.progress),
                contested: u8::from(src.contested),
            };
        }
        let players = self.players.iter().map(RoomPlayer::to_snap).collect();
        ServerMsg::WorldSnapshot {
            tick: self.tick,
            vanguard_tickets: self.vanguard_tickets,
            dominion_tickets: self.dominion_tickets,
            match_phase: self.match_phase,
            cp_count: self.cp_count as u8,
            cps,
            players,
        }
    }

    fn check_victory(&mut self, rematch_sec: f32) -> bool {
        if self.match_phase != MATCH_PHASE_PLAYING {
            return false;
        }
        if self.dominion_tickets == 0 {
            self.match_phase = MATCH_PHASE_VANGUARD_WIN;
            self.enter_intermission(rematch_sec);
            true
        } else if self.vanguard_tickets == 0 {
            self.match_phase = MATCH_PHASE_DOMINION_WIN;
            self.enter_intermission(rematch_sec);
            true
        } else {
            false
        }
    }
}

pub struct BrokerState {
    config: BrokerConfig,
    started_at: Instant,
    rng_state: u64,
    rooms: HashMap<String, Room>,
    conns: HashMap<u64, ConnSession>,
}

impl BrokerState {
    pub fn new(config: BrokerConfig) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x4F52_4249_5441_4C31);
        Self {
            config,
            started_at: Instant::now(),
            rng_state: nanos ^ 0x9E37_79B9_7F4A_7C15,
            rooms: HashMap::new(),
            conns: HashMap::new(),
        }
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.rng_state = x;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    fn generate_room_code(&mut self) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        for _ in 0..128 {
            let mut code = String::with_capacity(4);
            let mut r = self.next_rand();
            for _ in 0..4 {
                code.push(ALPHABET[(r as usize) % ALPHABET.len()] as char);
                r >>= 8;
            }
            if code != "QUICK" && !self.rooms.contains_key(&code) {
                return code;
            }
        }
        format!("R{:03}", (self.next_rand() % 1000) as u32)
    }

    fn server_time_ms(&self, now: Instant) -> u32 {
        now.saturating_duration_since(self.started_at).as_millis() as u32
    }

    fn server_time_ms_u64(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.started_at).as_millis() as u64
    }

    pub fn handle_cmd(&mut self, cmd: BrokerCmd, now: Instant) {
        match cmd {
            BrokerCmd::GetHealth { reply } => {
                let players = self.rooms.values().map(|r| r.players.len()).sum();
                let summary = HealthSummary {
                    version: PROTOCOL_VERSION,
                    rooms: self.rooms.len(),
                    players,
                    uptime_sec: now.saturating_duration_since(self.started_at).as_secs(),
                };
                let _ = reply.send(summary);
            }
            BrokerCmd::ListRooms { reply } => {
                let mut list: Vec<RoomSummary> = self.rooms.values().map(Room::summary).collect();
                list.sort_by(|a, b| b.players.cmp(&a.players).then_with(|| a.code.cmp(&b.code)));
                let _ = reply.send(list);
            }
            BrokerCmd::CreateRoom { params, reply } => {
                let res = self.create_room_inner(params, now);
                let _ = reply.send(res);
            }
            BrokerCmd::RegisterConn {
                conn_id,
                url_room,
                outbound,
            } => {
                let clean_url_room = url_room
                    .map(|s| normalize_room_code(&s))
                    .filter(|s| !s.is_empty());
                self.conns.insert(
                    conn_id,
                    ConnSession {
                        url_room: clean_url_room,
                        room_code: None,
                        player_id: None,
                        outbound,
                        last_activity: now,
                        last_keepalive_sent: now,
                    },
                );
            }
            BrokerCmd::ClientPacket { conn_id, bytes } => {
                if let Some(conn) = self.conns.get_mut(&conn_id) {
                    conn.last_activity = now;
                } else {
                    return;
                }
                match ClientMsg::decode(&bytes) {
                    Ok(msg) => self.handle_client_msg(conn_id, msg, now),
                    Err(err) => {
                        self.send_error(conn_id, ERR_INVALID_MSG, err.as_ascii());
                    }
                }
            }
            BrokerCmd::ClientActivity {
                conn_id,
                pong_payload,
            } => {
                let (room_code, player_id) = match self.conns.get_mut(&conn_id) {
                    Some(c) => {
                        c.last_activity = now;
                        (c.room_code.clone(), c.player_id)
                    }
                    None => return,
                };
                let now_ms = self.server_time_ms_u64(now);
                if let (Some(payload), Some(rc), Some(pid)) = (pong_payload, room_code, player_id)
                    && payload.len() == 8
                    && let Some(room) = self.rooms.get_mut(&rc)
                    && let Some(p) = room.players.iter_mut().find(|p| p.player_id == pid)
                {
                    let sent_ms = u64::from_le_bytes([
                        payload[0], payload[1], payload[2], payload[3], payload[4], payload[5],
                        payload[6], payload[7],
                    ]);
                    let rtt = now_ms.saturating_sub(sent_ms);
                    p.ping_ms = rtt.min(9999) as u16;
                }
            }
            BrokerCmd::Disconnect { conn_id } => {
                self.remove_conn(conn_id, now, false);
            }
            BrokerCmd::Shutdown => {}
        }
    }

    fn create_room_inner(
        &mut self,
        params: RoomCreateParams,
        now: Instant,
    ) -> Result<RoomSummary, (u16, &'static str)> {
        let code = if let Some(ref raw) = params.code {
            let clean = normalize_room_code(raw);
            if clean.len() < 2 || clean.len() > ROOM_CODE_LEN || clean == "QUICK" {
                return Err((400, "INVALID ROOM CODE"));
            }
            if self.rooms.contains_key(&clean) {
                return Err((409, "ROOM CODE ALREADY EXISTS"));
            }
            clean
        } else {
            self.generate_room_code()
        };
        let seed = params
            .seed
            .unwrap_or_else(|| (self.next_rand() as u32).max(1));
        let room = Room::new(code.clone(), &params, seed, now);
        let summary = room.summary();
        self.rooms.insert(code, room);
        Ok(summary)
    }

    fn send_msg(&self, conn_id: u64, msg: &ServerMsg) -> bool {
        let Some(conn) = self.conns.get(&conn_id) else {
            return false;
        };
        let encoded = msg.encode();
        !matches!(
            conn.outbound.try_send(OutboundFrame::Binary(encoded)),
            Err(TrySendError::Disconnected(_))
        )
    }

    fn send_error(&self, conn_id: u64, code: u8, text: &str) {
        let _ = self.send_msg(
            conn_id,
            &ServerMsg::Error {
                code,
                message: encode_ascii_fixed(text),
            },
        );
    }

    fn broadcast_room(&self, room_code: &str, msg: &ServerMsg, exclude_conn: Option<u64>) {
        let Some(room) = self.rooms.get(room_code) else {
            return;
        };
        let encoded = msg.encode();
        for p in &room.players {
            if exclude_conn == Some(p.conn_id) {
                continue;
            }
            if let Some(conn) = self.conns.get(&p.conn_id) {
                let _ = conn
                    .outbound
                    .try_send(OutboundFrame::Binary(encoded.clone()));
            }
        }
    }

    fn handle_client_msg(&mut self, conn_id: u64, msg: ClientMsg, now: Instant) {
        match msg {
            ClientMsg::Ping { client_time_ms } => {
                let server_time_ms = self.server_time_ms(now);
                let _ = self.send_msg(
                    conn_id,
                    &ServerMsg::Pong {
                        client_time_ms,
                        server_time_ms,
                    },
                );
            }
            ClientMsg::Join {
                callsign,
                room_code,
                faction_pref,
                class_id,
            } => {
                self.handle_join(conn_id, callsign, room_code, faction_pref, class_id, now);
            }
            other => {
                let (room_code, player_id) = match self.conns.get(&conn_id) {
                    Some(c) => match (&c.room_code, c.player_id) {
                        (Some(rc), Some(pid)) => (rc.clone(), pid),
                        _ => {
                            self.send_error(conn_id, ERR_NOT_JOINED, "JOIN REQUIRED BEFORE PLAY");
                            return;
                        }
                    },
                    None => return,
                };
                match other {
                    ClientMsg::PlayerState {
                        seq,
                        pos,
                        vel,
                        yaw,
                        pitch,
                        state_flags,
                        vehicle_kind,
                        anim_phase,
                        ..
                    } => {
                        let lock_broadcast = self.rooms.get_mut(&room_code).and_then(|room| {
                            let mut spawned_now = false;
                            if let Some(p) =
                                room.players.iter_mut().find(|p| p.player_id == player_id)
                                && (!p.has_state_seq
                                    || seq.wrapping_sub(p.last_state_seq) < 0x8000_0000)
                            {
                                p.has_state_seq = true;
                                p.last_state_seq = seq;
                                p.pos = pos;
                                p.vel = vel;
                                p.yaw = yaw;
                                p.pitch = pitch;
                                p.vehicle_kind = vehicle_kind.min(2);
                                p.anim_phase = anim_phase;
                                // Preserve server-authoritative STATE_ALIVE bit
                                let alive_bit = if p.alive { STATE_ALIVE } else { 0 };
                                p.state_flags = (state_flags & !STATE_ALIVE) | alive_bit;
                                if p.alive && (state_flags & STATE_ALIVE) != 0 {
                                    spawned_now = true;
                                }
                            }
                            if spawned_now && room.mark_player_spawned(player_id) {
                                Some(room.build_room_config_state())
                            } else {
                                None
                            }
                        });
                        if let Some(cfg_msg) = lock_broadcast {
                            self.broadcast_room(&room_code, &cfg_msg, None);
                        }
                    }
                    ClientMsg::FireEvent {
                        origin,
                        dir,
                        weapon_kind,
                        speed,
                        damage,
                        ..
                    } => {
                        let (shooter_info, lock_broadcast) = self
                            .rooms
                            .get_mut(&room_code)
                            .map(|room| {
                                let info = room
                                    .players
                                    .iter()
                                    .find(|p| p.player_id == player_id && p.alive)
                                    .map(|p| (p.player_id, p.faction));
                                let lock_msg =
                                    if info.is_some() && room.mark_player_spawned(player_id) {
                                        Some(room.build_room_config_state())
                                    } else {
                                        None
                                    };
                                (info, lock_msg)
                            })
                            .unwrap_or((None, None));
                        if let Some(cfg_msg) = lock_broadcast {
                            self.broadcast_room(&room_code, &cfg_msg, None);
                        }
                        if let Some((shooter_id, faction)) = shooter_info {
                            let remote = ServerMsg::RemoteFire {
                                shooter_id,
                                origin,
                                dir,
                                weapon_kind,
                                faction,
                                speed: speed.clamp(0.0, 2000.0),
                                damage: damage.clamp(0.0, 200.0),
                            };
                            self.broadcast_room(&room_code, &remote, Some(conn_id));
                        }
                    }
                    ClientMsg::DamageClaim {
                        target_player_id,
                        damage,
                        headshot,
                        ..
                    } => {
                        self.handle_damage_claim(
                            &room_code,
                            player_id,
                            target_player_id,
                            damage,
                            headshot,
                            now,
                        );
                    }
                    ClientMsg::CpAction {
                        cp_index,
                        faction,
                        delta,
                    } => {
                        self.handle_cp_action(&room_code, player_id, cp_index, faction, delta, now);
                    }
                    ClientMsg::RespawnReq {
                        cp_index, class_id, ..
                    } => {
                        let lock_broadcast = self.rooms.get_mut(&room_code).and_then(|room| {
                            if room.match_phase != MATCH_PHASE_PLAYING {
                                return None;
                            }
                            let mut respawned_now = false;
                            if let Some(p) =
                                room.players.iter_mut().find(|p| p.player_id == player_id)
                                && !p.alive
                            {
                                let valid_cp =
                                    (cp_index as usize).min(room.cp_count.saturating_sub(1)) as u8;
                                let valid_class = class_id.min(6);
                                if p.respawn_timer <= 0.0 {
                                    p.apply_class_and_respawn(valid_class);
                                    respawned_now = true;
                                } else {
                                    p.pending_respawn = Some((valid_cp, valid_class));
                                }
                            }
                            if respawned_now && room.mark_player_spawned(player_id) {
                                Some(room.build_room_config_state())
                            } else {
                                None
                            }
                        });
                        if let Some(cfg_msg) = lock_broadcast {
                            self.broadcast_room(&room_code, &cfg_msg, None);
                        }
                    }
                    ClientMsg::ChatPing { preset_id } => {
                        let ping_msg = self.rooms.get_mut(&room_code).and_then(|room| {
                            let p = room.players.iter_mut().find(|p| p.player_id == player_id)?;
                            if let Some(last) = p.last_chat_ping
                                && now.saturating_duration_since(last) < Duration::from_secs(1)
                            {
                                return None;
                            }
                            p.last_chat_ping = Some(now);
                            Some(ServerMsg::TacticalPing {
                                sender_id: p.player_id,
                                sender_name: p.callsign,
                                faction: p.faction,
                                preset_id: if preset_id < 5 { preset_id } else { 0 },
                            })
                        });
                        if let Some(m) = ping_msg {
                            self.broadcast_room(&room_code, &m, None);
                        }
                    }
                    ClientMsg::RoomConfigReq {
                        seed,
                        biome,
                        archetype,
                        density,
                        map_size,
                        weather,
                    } => {
                        self.handle_room_config_req(
                            conn_id, &room_code, seed, biome, archetype, density, map_size, weather,
                        );
                    }
                    ClientMsg::SwitchSideReq { target_faction } => {
                        self.handle_switch_side_req(
                            conn_id,
                            &room_code,
                            player_id,
                            target_faction,
                            now,
                        );
                    }
                    ClientMsg::IntermissionReady { ready } => {
                        self.handle_intermission_ready(&room_code, player_id, ready);
                    }
                    ClientMsg::Join { .. } | ClientMsg::Ping { .. } => unreachable!(),
                }
            }
        }
    }

    fn handle_join(
        &mut self,
        conn_id: u64,
        raw_callsign: [u8; CALLSIGN_LEN],
        raw_room_code: [u8; ROOM_CODE_LEN],
        faction_pref: u8,
        class_id: u8,
        now: Instant,
    ) {
        // If already in a room, leave the old room cleanly first
        if self
            .conns
            .get(&conn_id)
            .and_then(|c| c.room_code.as_ref())
            .is_some()
        {
            self.leave_room_only(conn_id, now);
        }

        let url_room = self.conns.get(&conn_id).and_then(|c| c.url_room.clone());
        let msg_room = normalize_room_code(&decode_ascii_str(&raw_room_code));
        let requested = if !msg_room.is_empty() && msg_room != "QUICK" {
            Some(msg_room)
        } else if let Some(u) = url_room
            && !u.is_empty()
            && u != "QUICK"
        {
            Some(u)
        } else {
            None
        };

        let target_code = match requested {
            Some(code) => {
                if let Some(room) = self.rooms.get(&code) {
                    if room.players.len() >= MAX_PLAYERS_PER_ROOM {
                        self.send_error(conn_id, ERR_ROOM_FULL, "ROOM IS FULL");
                        return;
                    }
                    code
                } else {
                    self.send_error(conn_id, ERR_ROOM_NOT_FOUND, "ROOM NOT FOUND");
                    return;
                }
            }
            None => {
                // QUICK match: pick fullest open room, or create a brand-new room
                let best = self
                    .rooms
                    .values()
                    .filter(|r| r.players.len() < MAX_PLAYERS_PER_ROOM)
                    .max_by(|a, b| {
                        a.players
                            .len()
                            .cmp(&b.players.len())
                            .then_with(|| b.code.cmp(&a.code))
                    })
                    .map(|r| r.code.clone());
                if let Some(code) = best {
                    code
                } else {
                    let code = self.generate_room_code();
                    let seed = (self.next_rand() as u32).max(1);
                    let room = Room::new(code.clone(), &RoomCreateParams::default(), seed, now);
                    self.rooms.insert(code.clone(), room);
                    code
                }
            }
        };

        let server_time_ms = self.server_time_ms(now);
        let (welcome, joined_msg, initial_snap, room_cfg, in_intermission, player_id) = {
            let room = self
                .rooms
                .get_mut(&target_code)
                .expect("target room exists");
            let player_id = room.alloc_player_id();
            let mut callsign = sanitize_ascii_array(raw_callsign);
            if callsign[0] == 0 {
                let fallback = format!("PILOT-{player_id:04}");
                callsign = encode_ascii_fixed(&fallback);
            }
            let pref = if faction_pref <= FACTION_AUTO {
                faction_pref
            } else {
                FACTION_AUTO
            };
            let faction = room.assign_faction(pref);
            let player = RoomPlayer::new(conn_id, player_id, callsign, faction, class_id, now);
            room.players.push(player);
            room.empty_since = None;

            let welcome = ServerMsg::Welcome {
                player_id,
                room_code: room.code_wire,
                seed: room.seed,
                biome: room.biome,
                archetype: room.archetype,
                density: room.density,
                map_size: room.map_size,
                weather: room.weather,
                assigned_faction: faction,
                tick_rate_hz: TICK_RATE_HZ,
                server_time_ms,
            };
            let joined_msg = ServerMsg::PlayerJoined {
                player_id,
                callsign,
                faction,
            };
            let initial_snap = room.build_snapshot();
            let room_cfg = room.build_room_config_state();
            let in_intermission = room.match_phase != MATCH_PHASE_PLAYING;
            (
                welcome,
                joined_msg,
                initial_snap,
                room_cfg,
                in_intermission,
                player_id,
            )
        };

        if let Some(conn) = self.conns.get_mut(&conn_id) {
            conn.room_code = Some(target_code.clone());
            conn.player_id = Some(player_id);
        }

        let _ = self.send_msg(conn_id, &welcome);
        let _ = self.send_msg(conn_id, &initial_snap);
        if in_intermission {
            self.broadcast_room(&target_code, &room_cfg, None);
        } else {
            let _ = self.send_msg(conn_id, &room_cfg);
        }
        self.broadcast_room(&target_code, &joined_msg, Some(conn_id));
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_room_config_req(
        &mut self,
        conn_id: u64,
        room_code: &str,
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
    ) {
        let outcome = {
            let Some(room) = self.rooms.get_mut(room_code) else {
                return;
            };
            if room.match_phase != MATCH_PHASE_PLAYING {
                let (s, b, a, d, ms, w) =
                    Room::sanitize_map_tuple(seed, biome, archetype, density, map_size, weather);
                room.next_seed = s;
                room.next_biome = b;
                room.next_archetype = a;
                room.next_density = d;
                room.next_map_size = ms;
                room.next_weather = w;
                Ok((room.build_room_config_state(), None))
            } else if room.map_locked || room.spawned_player_count() > 0 {
                room.map_locked = true;
                Err(ERR_MAP_LOCKED)
            } else {
                room.apply_pre_spawn_config(seed, biome, archetype, density, map_size, weather);
                Ok((room.build_room_config_state(), Some(room.build_snapshot())))
            }
        };

        match outcome {
            Ok((cfg_msg, snap_opt)) => {
                self.broadcast_room(room_code, &cfg_msg, None);
                if let Some(snap) = snap_opt {
                    self.broadcast_room(room_code, &snap, None);
                }
            }
            Err(code) => {
                self.send_error(conn_id, code, "MAP LOCKED // MATCH IN PROGRESS");
            }
        }
    }

    fn handle_switch_side_req(
        &mut self,
        conn_id: u64,
        room_code: &str,
        player_id: u16,
        target_faction: u8,
        now: Instant,
    ) {
        if target_faction != FACTION_VANGUARD && target_faction != FACTION_DOMINION {
            self.send_error(conn_id, ERR_INVALID_MSG, "INVALID FACTION");
            return;
        }
        let cooldown = self.config.side_switch_cooldown;

        let result = {
            let Some(room) = self.rooms.get_mut(room_code) else {
                return;
            };
            let Some(p_idx) = room.players.iter().position(|p| p.player_id == player_id) else {
                return;
            };
            if room.players[p_idx].faction == target_faction {
                Ok((
                    ServerMsg::SideChanged {
                        player_id,
                        new_faction: target_faction,
                    },
                    None,
                ))
            } else if let Some(last) = room.players[p_idx].last_side_switch
                && now.saturating_duration_since(last) < cooldown
            {
                Err((ERR_RATE_LIMITED, "SIDE SWITCH COOLDOWN"))
            } else {
                let total = room.players.len();
                let target_cnt = room
                    .players
                    .iter()
                    .filter(|p| p.faction == target_faction)
                    .count();
                let other_cnt = total.saturating_sub(target_cnt);
                let half = MAX_PLAYERS_PER_ROOM / 2;
                let allowed = if total <= 4 {
                    target_cnt < half
                } else {
                    target_cnt < half && target_cnt <= other_cnt + 1
                };
                if !allowed {
                    Err((ERR_TEAM_FULL, "TEAM FULL // BALANCE LOCK"))
                } else {
                    let in_playing = room.match_phase == MATCH_PHASE_PLAYING;
                    let p = &mut room.players[p_idx];
                    p.faction = target_faction;
                    p.last_side_switch = Some(now);
                    // Remap asymmetric faction-exclusive elite slot (Infiltrator 5 <-> Aegis 6)
                    if target_faction == FACTION_VANGUARD && p.class_id == 5 {
                        p.class_id = 6;
                    } else if target_faction == FACTION_DOMINION && p.class_id == 6 {
                        p.class_id = 5;
                    }
                    let (max_hp, max_shield) = class_vitality(p.class_id, p.faction);
                    p.max_hp = max_hp;
                    p.max_shield = max_shield;
                    if in_playing {
                        // Force clean redeploy on new team's Command Post (anti-teleport-backstab)
                        if p.alive {
                            p.alive = false;
                            p.hp = 0.0;
                            p.shield = 0.0;
                            p.state_flags &= !STATE_ALIVE;
                            p.vehicle_kind = VEHICLE_FOOT;
                            p.respawn_timer = 0.0;
                        }
                        p.pending_respawn = None;
                        p.time_since_damage = 0.0;
                    }
                    Ok((
                        ServerMsg::SideChanged {
                            player_id,
                            new_faction: target_faction,
                        },
                        Some(room.build_snapshot()),
                    ))
                }
            }
        };

        match result {
            Ok((side_msg, snap_opt)) => {
                if let Some(snap) = snap_opt {
                    self.broadcast_room(room_code, &side_msg, None);
                    self.broadcast_room(room_code, &snap, None);
                } else {
                    let _ = self.send_msg(conn_id, &side_msg);
                }
            }
            Err((code, msg)) => {
                self.send_error(conn_id, code, msg);
            }
        }
    }

    fn handle_intermission_ready(&mut self, room_code: &str, player_id: u16, ready: bool) {
        let outcome = {
            let Some(room) = self.rooms.get_mut(room_code) else {
                return;
            };
            if room.match_phase == MATCH_PHASE_PLAYING {
                return;
            }
            if let Some(p) = room.players.iter_mut().find(|p| p.player_id == player_id) {
                p.intermission_ready = ready;
            }
            if !room.players.is_empty() && room.players.iter().all(|p| p.intermission_ready) {
                let reset_msg = room.launch_next_round();
                let cfg_msg = room.build_room_config_state();
                let snap_msg = room.build_snapshot();
                (Some(reset_msg), cfg_msg, Some(snap_msg))
            } else {
                (None, room.build_room_config_state(), None)
            }
        };

        let (reset_opt, cfg_msg, snap_opt) = outcome;
        if let Some(reset_msg) = reset_opt {
            self.broadcast_room(room_code, &reset_msg, None);
        }
        self.broadcast_room(room_code, &cfg_msg, None);
        if let Some(snap_msg) = snap_opt {
            self.broadcast_room(room_code, &snap_msg, None);
        }
    }

    fn handle_damage_claim(
        &mut self,
        room_code: &str,
        attacker_id: u16,
        target_player_id: u16,
        raw_damage: u16,
        headshot: bool,
        now: Instant,
    ) {
        if raw_damage == 0 || attacker_id == target_player_id {
            return;
        }
        let rematch_sec = self.config.rematch_sec;
        let respawn_sec = self.config.respawn_sec;

        let outcome = {
            let Some(room) = self.rooms.get_mut(room_code) else {
                return;
            };
            if room.match_phase != MATCH_PHASE_PLAYING {
                return;
            }
            let Some(att_idx) = room.players.iter().position(|p| p.player_id == attacker_id) else {
                return;
            };
            let Some(vic_idx) = room
                .players
                .iter()
                .position(|p| p.player_id == target_player_id)
            else {
                return;
            };
            if !room.players[att_idx].alive
                || !room.players[vic_idx].alive
                || room.players[att_idx].faction == room.players[vic_idx].faction
            {
                return;
            }

            // Sliding 1-second rate & damage ceiling per attacker
            let att = &mut room.players[att_idx];
            if now.saturating_duration_since(att.dmg_window_start) >= Duration::from_secs(1) {
                att.dmg_window_start = now;
                att.dmg_claims_in_window = 0;
                att.dmg_points_in_window = 0;
            }
            if att.dmg_claims_in_window >= MAX_DMG_CLAIMS_PER_SEC {
                return;
            }
            let single_cap = if headshot {
                MAX_SINGLE_HEADSHOT_DMG
            } else {
                MAX_SINGLE_BODY_DMG
            };
            let remaining_budget = MAX_DMG_POINTS_PER_SEC.saturating_sub(att.dmg_points_in_window);
            let effective = (raw_damage.min(single_cap) as u32).min(remaining_budget);
            if effective == 0 {
                return;
            }
            att.dmg_claims_in_window += 1;
            att.dmg_points_in_window += effective;

            let attacker_conn = att.conn_id;
            let killer_name = att.callsign;
            let killer_faction = att.faction;

            // Apply shield absorption first, then HP
            let vic = &mut room.players[vic_idx];
            let mut dmg = effective as f32;
            let shield_hit = vic.shield.min(dmg);
            vic.shield -= shield_hit;
            dmg -= shield_hit;
            vic.hp = (vic.hp - dmg).max(0.0);
            vic.time_since_damage = 0.0;

            let victim_conn = vic.conn_id;
            let victim_name = vic.callsign;
            let victim_faction = vic.faction;
            let killed = vic.hp <= 0.0;
            if killed {
                vic.alive = false;
                vic.hp = 0.0;
                vic.shield = 0.0;
                vic.state_flags &= !STATE_ALIVE;
                vic.respawn_timer = respawn_sec;
                vic.pending_respawn = None;
                vic.deaths = vic.deaths.saturating_add(1);
            }
            let new_hp = vic.hp.ceil().clamp(0.0, u16::MAX as f32) as u16;
            let new_shield = vic.shield.ceil().clamp(0.0, u16::MAX as f32) as u16;

            let mut cfg_broadcast = None;
            if killed {
                let att = &mut room.players[att_idx];
                att.kills = att.kills.saturating_add(1);
                att.score = att.score.saturating_add(if headshot { 125 } else { 100 });
                if victim_faction == FACTION_VANGUARD {
                    room.vanguard_tickets = room.vanguard_tickets.saturating_sub(1);
                } else {
                    room.dominion_tickets = room.dominion_tickets.saturating_sub(1);
                }
                if room.check_victory(rematch_sec) {
                    cfg_broadcast = Some(room.build_room_config_state());
                }
            }
            if cfg_broadcast.is_none() && room.mark_player_spawned(attacker_id) {
                cfg_broadcast = Some(room.build_room_config_state());
            }

            let hit_msg = ServerMsg::HitConfirm {
                attacker_id,
                victim_id: target_player_id,
                new_hp,
                new_shield,
                killed,
                headshot,
            };
            let kill_msg = if killed {
                Some(ServerMsg::KillEvent {
                    killer_id: attacker_id,
                    killer_name,
                    victim_id: target_player_id,
                    victim_name,
                    killer_faction,
                    victim_faction,
                    headshot,
                })
            } else {
                None
            };
            (attacker_conn, victim_conn, hit_msg, kill_msg, cfg_broadcast)
        };

        let (attacker_conn, victim_conn, hit_msg, kill_msg, cfg_broadcast) = outcome;
        let _ = self.send_msg(attacker_conn, &hit_msg);
        let _ = self.send_msg(victim_conn, &hit_msg);
        if let Some(km) = kill_msg {
            self.broadcast_room(room_code, &km, None);
        }
        if let Some(cfg_msg) = cfg_broadcast {
            self.broadcast_room(room_code, &cfg_msg, None);
        }
    }

    fn handle_cp_action(
        &mut self,
        room_code: &str,
        player_id: u16,
        cp_index: u8,
        faction: u8,
        delta: f32,
        now: Instant,
    ) {
        let Some(room) = self.rooms.get_mut(room_code) else {
            return;
        };
        if room.match_phase != MATCH_PHASE_PLAYING {
            return;
        }
        let idx = cp_index as usize;
        if idx >= room.cp_count || !delta.is_finite() {
            return;
        }
        let Some(p_idx) = room.players.iter().position(|p| p.player_id == player_id) else {
            return;
        };
        if !room.players[p_idx].alive || room.players[p_idx].faction != faction {
            return;
        }
        let p = &mut room.players[p_idx];
        if now.saturating_duration_since(p.cp_window_start) >= Duration::from_secs(1) {
            p.cp_window_start = now;
            p.cp_delta_in_window = 0.0;
        }
        let step = delta
            .abs()
            .clamp(0.0, MAX_CP_DELTA_PER_ACTION)
            .min((MAX_CP_DELTA_PER_SEC - p.cp_delta_in_window).max(0.0));
        if step <= 0.0 {
            return;
        }
        p.cp_delta_in_window += step;

        let sim_t = room.sim_time_sec;
        let cp = &mut room.cps[idx];
        if faction == FACTION_VANGUARD {
            cp.last_van_push_sec = sim_t;
        } else {
            cp.last_dom_push_sec = sim_t;
        }
        let van_active = (sim_t - cp.last_van_push_sec) <= CP_CONTESTED_WINDOW_SEC;
        let dom_active = (sim_t - cp.last_dom_push_sec) <= CP_CONTESTED_WINDOW_SEC;
        cp.contested = van_active && dom_active;

        let signed = if faction == FACTION_VANGUARD {
            step
        } else {
            -step
        };
        let eff = if cp.contested { signed * 0.25 } else { signed };
        cp.progress = (cp.progress + eff).clamp(-1.0, 1.0);

        let mut awarded_capture = false;
        if cp.progress >= 1.0 {
            if cp.owner != FACTION_VANGUARD {
                cp.owner = FACTION_VANGUARD;
                awarded_capture = faction == FACTION_VANGUARD;
            }
        } else if cp.progress <= -1.0 {
            if cp.owner != FACTION_DOMINION {
                cp.owner = FACTION_DOMINION;
                awarded_capture = faction == FACTION_DOMINION;
            }
        } else if (cp.owner == FACTION_VANGUARD && cp.progress <= 0.0)
            || (cp.owner == FACTION_DOMINION && cp.progress >= 0.0)
        {
            cp.owner = FACTION_NEUTRAL;
        }

        if awarded_capture {
            room.players[p_idx].score = room.players[p_idx].score.saturating_add(150);
        }
        let lock_msg = if room.mark_player_spawned(player_id) {
            Some(room.build_room_config_state())
        } else {
            None
        };
        if let Some(cfg_msg) = lock_msg {
            self.broadcast_room(room_code, &cfg_msg, None);
        }
    }

    fn leave_room_only(&mut self, conn_id: u64, now: Instant) {
        let (room_code, player_id) = match self.conns.get_mut(&conn_id) {
            Some(c) => (c.room_code.take(), c.player_id.take()),
            None => return,
        };
        if let (Some(rc), Some(pid)) = (room_code, player_id) {
            let (left_msg, cfg_msg) = if let Some(room) = self.rooms.get_mut(&rc) {
                let removed = room
                    .players
                    .iter()
                    .position(|p| p.player_id == pid)
                    .map(|idx| room.players.remove(idx));
                let cfg_update = if room.players.is_empty() {
                    room.empty_since = Some(now);
                    room.map_locked = false;
                    None
                } else if room.match_phase != MATCH_PHASE_PLAYING {
                    Some(room.build_room_config_state())
                } else {
                    None
                };
                let lm = removed.map(|p| ServerMsg::PlayerLeft {
                    player_id: p.player_id,
                    callsign: p.callsign,
                    faction: p.faction,
                });
                (lm, cfg_update)
            } else {
                (None, None)
            };
            if let Some(m) = left_msg {
                self.broadcast_room(&rc, &m, Some(conn_id));
            }
            if let Some(cm) = cfg_msg {
                self.broadcast_room(&rc, &cm, None);
            }
        }
    }

    fn remove_conn(&mut self, conn_id: u64, now: Instant, send_close: bool) {
        self.leave_room_only(conn_id, now);
        if let Some(conn) = self.conns.remove(&conn_id)
            && send_close
        {
            let _ = conn.outbound.try_send(OutboundFrame::Close(1001));
        }
    }

    pub fn tick(&mut self, now: Instant) {
        let dt = TICK_DT_SEC;
        let now_ms_bytes = self.server_time_ms_u64(now).to_le_bytes().to_vec();

        // 1. Keepalive Pings (15s) and Idle Client Drop (20s)
        let mut stale_conns = Vec::new();
        for (&conn_id, conn) in &mut self.conns {
            if now.saturating_duration_since(conn.last_activity) >= self.config.idle_timeout {
                stale_conns.push(conn_id);
                continue;
            }
            if now.saturating_duration_since(conn.last_keepalive_sent)
                >= self.config.keepalive_interval
            {
                conn.last_keepalive_sent = now;
                if matches!(
                    conn.outbound
                        .try_send(OutboundFrame::Ping(now_ms_bytes.clone())),
                    Err(TrySendError::Disconnected(_))
                ) {
                    stale_conns.push(conn_id);
                }
            }
        }
        for conn_id in stale_conns {
            self.remove_conn(conn_id, now, true);
        }

        // 2. Step every active room at 20 Hz
        let mut resets: Vec<(String, ServerMsg)> = Vec::new();
        let mut config_updates: Vec<(String, ServerMsg)> = Vec::new();
        let mut snapshots: Vec<(String, Vec<u8>)> = Vec::new();
        let mut gc_rooms: Vec<String> = Vec::new();
        let rematch_sec = self.config.rematch_sec;

        let room_keys: Vec<String> = self.rooms.keys().cloned().collect();
        for key in room_keys {
            let Some(room) = self.rooms.get_mut(&key) else {
                continue;
            };

            if room.players.is_empty() {
                let empty_since = *room.empty_since.get_or_insert(now);
                let age = now.saturating_duration_since(room.created_at);
                let empty_for = now.saturating_duration_since(empty_since);
                if age >= self.config.room_create_grace && empty_for >= self.config.empty_room_gc {
                    gc_rooms.push(key);
                }
                continue;
            }

            room.tick = room.tick.wrapping_add(1);
            room.sim_time_sec += dt;

            // Update CP contested decay & count ownership
            let mut van_cps = 0usize;
            let mut dom_cps = 0usize;
            for cp in room.cps.iter_mut().take(room.cp_count) {
                let van_active =
                    (room.sim_time_sec - cp.last_van_push_sec) <= CP_CONTESTED_WINDOW_SEC;
                let dom_active =
                    (room.sim_time_sec - cp.last_dom_push_sec) <= CP_CONTESTED_WINDOW_SEC;
                cp.contested = van_active && dom_active;
                if cp.owner == FACTION_VANGUARD {
                    van_cps += 1;
                } else if cp.owner == FACTION_DOMINION {
                    dom_cps += 1;
                }
            }

            if room.match_phase == MATCH_PHASE_PLAYING {
                // Majority CP ticket bleed
                let majority = room.cp_count / 2;
                if van_cps > dom_cps && van_cps > majority {
                    room.bleed_accum += ((van_cps - dom_cps) as f32) * 0.45 * dt;
                    while room.bleed_accum >= 1.0 {
                        room.bleed_accum -= 1.0;
                        room.dominion_tickets = room.dominion_tickets.saturating_sub(1);
                    }
                } else if dom_cps > van_cps && dom_cps > majority {
                    room.bleed_accum += ((dom_cps - van_cps) as f32) * 0.45 * dt;
                    while room.bleed_accum >= 1.0 {
                        room.bleed_accum -= 1.0;
                        room.vanguard_tickets = room.vanguard_tickets.saturating_sub(1);
                    }
                } else {
                    room.bleed_accum = 0.0;
                }
                if room.check_victory(rematch_sec) {
                    config_updates.push((key.clone(), room.build_room_config_state()));
                }

                // Player shield regen & respawn timers
                let mut any_respawned = false;
                for p in &mut room.players {
                    if p.alive {
                        p.time_since_damage += dt;
                        let (regen_delay, regen_rate) = if p.faction == FACTION_VANGUARD {
                            (2.6f32, 16.0f32)
                        } else {
                            (3.6f32, 11.0f32)
                        };
                        if p.time_since_damage >= regen_delay && p.shield < p.max_shield {
                            p.shield = (p.shield + regen_rate * dt).min(p.max_shield);
                        }
                    } else {
                        p.respawn_timer = (p.respawn_timer - dt).max(0.0);
                        if p.respawn_timer <= 0.0
                            && let Some((_cp, class_id)) = p.pending_respawn.take()
                        {
                            p.apply_class_and_respawn(class_id);
                            p.has_spawned = true;
                            any_respawned = true;
                        }
                    }
                }
                if any_respawned && !room.map_locked && room.match_phase == MATCH_PHASE_PLAYING {
                    room.map_locked = true;
                    config_updates.push((key.clone(), room.build_room_config_state()));
                }
            } else {
                // Post-match Intermission countdown (default 15s, or early launch when all ready)
                room.rematch_timer = (room.rematch_timer - dt).max(0.0);
                let all_ready =
                    !room.players.is_empty() && room.players.iter().all(|p| p.intermission_ready);
                if room.rematch_timer <= 0.0 || all_ready {
                    let reset_msg = room.launch_next_round();
                    resets.push((key.clone(), reset_msg));
                    config_updates.push((key.clone(), room.build_room_config_state()));
                } else {
                    let secs = room.intermission_secs_u8();
                    if secs != room.last_intermission_secs {
                        room.last_intermission_secs = secs;
                        config_updates.push((key.clone(), room.build_room_config_state()));
                    }
                }
            }

            let snap_bytes = room.build_snapshot().encode();
            snapshots.push((key, snap_bytes));
        }

        for code in gc_rooms {
            self.rooms.remove(&code);
        }

        for (code, reset_msg) in resets {
            self.broadcast_room(&code, &reset_msg, None);
        }

        for (code, cfg_msg) in config_updates {
            self.broadcast_room(&code, &cfg_msg, None);
        }

        for (code, snap_bytes) in snapshots {
            if let Some(room) = self.rooms.get(&code) {
                for p in &room.players {
                    if let Some(conn) = self.conns.get(&p.conn_id) {
                        let _ = conn
                            .outbound
                            .try_send(OutboundFrame::Binary(snap_bytes.clone()));
                    }
                }
            }
        }
    }
}

pub fn normalize_room_code(raw: &str) -> String {
    let mut out = String::with_capacity(ROOM_CODE_LEN);
    for b in raw.bytes() {
        let up = b.to_ascii_uppercase();
        if up.is_ascii_alphanumeric() {
            out.push(up as char);
            if out.len() >= ROOM_CODE_LEN {
                break;
            }
        }
    }
    out
}

pub const fn map_size_config(map_size: u8) -> (usize, u16) {
    match map_size {
        0 => (4, 150), // Small
        2 => (7, 260), // Large
        _ => (5, 200), // Medium
    }
}

pub const fn class_vitality(class_id: u8, faction: u8) -> (f32, f32) {
    let (base_hp, base_shield) = match class_id {
        0 => (100.0, 40.0), // Trooper
        1 => (150.0, 65.0), // Heavy
        2 => (85.0, 35.0),  // Marksman
        3 => (105.0, 55.0), // Engineer
        4 => (115.0, 55.0), // Jet
        5 => (95.0, 45.0),  // Infiltrator
        _ => (135.0, 90.0), // Aegis
    };
    if faction == FACTION_DOMINION {
        (base_hp * 1.15, base_shield * 0.75)
    } else {
        (base_hp * 1.00, base_shield * 1.25)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain_msgs(rx: &Receiver<OutboundFrame>) -> Vec<ServerMsg> {
        let mut out = Vec::new();
        while let Ok(frame) = rx.try_recv() {
            if let OutboundFrame::Binary(bytes) = frame {
                out.push(ServerMsg::decode(&bytes).expect("valid server msg"));
            }
        }
        out
    }

    #[test]
    fn quick_match_autobalances_clamps_damage_captures_cp_and_rematches() {
        let cfg = BrokerConfig {
            respawn_sec: 0.1,
            rematch_sec: 0.1,
            ..BrokerConfig::default()
        };
        let mut broker = BrokerState::new(cfg);
        let t0 = Instant::now();

        let (tx1, rx1) = mpsc::sync_channel(64);
        let (tx2, rx2) = mpsc::sync_channel(64);
        broker.handle_cmd(
            BrokerCmd::RegisterConn {
                conn_id: 1,
                url_room: Some("QUICK".into()),
                outbound: tx1,
            },
            t0,
        );
        broker.handle_cmd(
            BrokerCmd::RegisterConn {
                conn_id: 2,
                url_room: Some("QUICK".into()),
                outbound: tx2,
            },
            t0,
        );

        let join1 = ClientMsg::Join {
            callsign: encode_ascii_fixed("alpha"),
            room_code: encode_ascii_fixed("QUICK"),
            faction_pref: FACTION_AUTO,
            class_id: 0,
        }
        .encode();
        let join2 = ClientMsg::Join {
            callsign: encode_ascii_fixed("bravo"),
            room_code: encode_ascii_fixed("QUICK"),
            faction_pref: FACTION_AUTO,
            class_id: 0,
        }
        .encode();
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: join1,
            },
            t0,
        );
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 2,
                bytes: join2,
            },
            t0,
        );

        let m1 = drain_msgs(&rx1);
        let m2 = drain_msgs(&rx2);
        let (p1_id, f1, code1) = m1
            .iter()
            .find_map(|m| match m {
                ServerMsg::Welcome {
                    player_id,
                    assigned_faction,
                    room_code,
                    ..
                } => Some((*player_id, *assigned_faction, *room_code)),
                _ => None,
            })
            .expect("p1 welcome");
        let (p2_id, f2, code2) = m2
            .iter()
            .find_map(|m| match m {
                ServerMsg::Welcome {
                    player_id,
                    assigned_faction,
                    room_code,
                    ..
                } => Some((*player_id, *assigned_faction, *room_code)),
                _ => None,
            })
            .expect("p2 welcome");

        assert_eq!(code1, code2);
        assert_eq!(f1, FACTION_VANGUARD);
        assert_eq!(f2, FACTION_DOMINION);

        // Single spoofed 9999 body damage claim must be clamped and MUST NOT instant-kill
        let spoof = ClientMsg::DamageClaim {
            target_player_id: p2_id,
            damage: 9999,
            headshot: false,
            weapon_kind: 0,
        }
        .encode();
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: spoof.clone(),
            },
            t0,
        );
        let hits = drain_msgs(&rx1);
        let first_hit = hits
            .iter()
            .find_map(|m| match m {
                ServerMsg::HitConfirm {
                    killed,
                    new_shield,
                    new_hp,
                    ..
                } => Some((*killed, *new_shield, *new_hp)),
                _ => None,
            })
            .expect("first HitConfirm");
        assert!(
            !first_hit.0,
            "clamped single shot must not one-shot full trooper"
        );
        assert_eq!(first_hit.1, 0, "shield absorbed first");
        assert!(first_hit.2 > 0);
        let _ = drain_msgs(&rx2);

        // Second clamped shot finishes the kill and deducts 1 Dominion ticket
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: spoof,
            },
            t0,
        );
        let post_kill = drain_msgs(&rx2);
        assert!(post_kill.iter().any(|m| matches!(
            m,
            ServerMsg::KillEvent {
                killer_id,
                victim_id,
                ..
            } if *killer_id == p1_id && *victim_id == p2_id
        )));
        let _ = drain_msgs(&rx1);

        let room_key = decode_ascii_str(&code1);
        assert_eq!(broker.rooms[&room_key].dominion_tickets, 199);

        // Capture neutral CP 1 for Vanguard
        let cap = ClientMsg::CpAction {
            cp_index: 1,
            faction: FACTION_VANGUARD,
            delta: 0.35,
        }
        .encode();
        for _ in 0..4 {
            broker.handle_cmd(
                BrokerCmd::ClientPacket {
                    conn_id: 1,
                    bytes: cap.clone(),
                },
                t0,
            );
        }
        assert_eq!(broker.rooms[&room_key].cps[1].owner, FACTION_VANGUARD);

        // Force victory and verify automatic MatchReset
        broker.rooms.get_mut(&room_key).unwrap().dominion_tickets = 0;
        broker
            .rooms
            .get_mut(&room_key)
            .unwrap()
            .check_victory(cfg.rematch_sec);
        assert_eq!(
            broker.rooms[&room_key].match_phase,
            MATCH_PHASE_VANGUARD_WIN
        );
        for _ in 0..4 {
            broker.tick(t0);
        }
        let reset_msgs = drain_msgs(&rx1);
        assert!(reset_msgs.iter().any(|m| matches!(
            m,
            ServerMsg::MatchReset {
                winner_faction: FACTION_VANGUARD,
                ..
            }
        )));
        assert_eq!(broker.rooms[&room_key].dominion_tickets, 200);
        assert_eq!(broker.rooms[&room_key].match_phase, MATCH_PHASE_PLAYING);
    }

    #[test]
    fn keepalive_idle_drop_and_empty_room_gc_work() {
        let cfg = BrokerConfig {
            keepalive_interval: Duration::from_millis(50),
            idle_timeout: Duration::from_millis(120),
            room_create_grace: Duration::from_millis(80),
            empty_room_gc: Duration::from_millis(80),
            ..BrokerConfig::default()
        };
        let mut broker = BrokerState::new(cfg);
        let t0 = Instant::now();

        let created = broker
            .create_room_inner(
                RoomCreateParams {
                    code: Some("TEST".into()),
                    ..RoomCreateParams::default()
                },
                t0,
            )
            .expect("create room");
        assert_eq!(created.code, "TEST");

        // During grace period, empty room must survive
        broker.tick(t0 + Duration::from_millis(40));
        assert!(broker.rooms.contains_key("TEST"));

        // Connect a player before GC
        let (tx, rx) = mpsc::sync_channel(32);
        broker.handle_cmd(
            BrokerCmd::RegisterConn {
                conn_id: 9,
                url_room: Some("TEST".into()),
                outbound: tx,
            },
            t0 + Duration::from_millis(40),
        );
        let join = ClientMsg::Join {
            callsign: encode_ascii_fixed("IDLE"),
            room_code: [0; ROOM_CODE_LEN],
            faction_pref: FACTION_AUTO,
            class_id: 0,
        }
        .encode();
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 9,
                bytes: join,
            },
            t0 + Duration::from_millis(40),
        );
        let _ = drain_msgs(&rx);

        // At +95ms (>50ms keepalive), server sends WS Ping
        broker.tick(t0 + Duration::from_millis(95));
        let mut saw_ping = false;
        while let Ok(frame) = rx.try_recv() {
            if matches!(frame, OutboundFrame::Ping(_)) {
                saw_ping = true;
            }
        }
        assert!(saw_ping, "expected keepalive ping frame");

        // At +200ms (>120ms idle), server drops idle client
        broker.tick(t0 + Duration::from_millis(200));
        assert!(!broker.conns.contains_key(&9));
        assert!(broker.rooms["TEST"].players.is_empty());

        // After empty_room_gc elapses, room is removed
        broker.tick(t0 + Duration::from_millis(300));
        assert!(!broker.rooms.contains_key("TEST"));
    }

    #[test]
    fn room_capacity_friendly_fire_rate_limit_and_majority_bleed() {
        let mut broker = BrokerState::new(BrokerConfig::default());
        let t0 = Instant::now();

        // MapSize CP counts: Small=4, Medium=5, Large=7
        assert_eq!(map_size_config(0), (4, 150));
        assert_eq!(map_size_config(1), (5, 200));
        assert_eq!(map_size_config(2), (7, 260));

        let created = broker
            .create_room_inner(
                RoomCreateParams {
                    code: Some("FULL".into()),
                    map_size: Some(0),
                    ..RoomCreateParams::default()
                },
                t0,
            )
            .expect("create room");
        assert_eq!(created.code, "FULL");

        // Fill all 16 slots with balanced Vanguard/Dominion teams
        let mut rxs = Vec::new();
        for i in 1..=16u64 {
            let (tx, rx) = mpsc::sync_channel(64);
            broker.handle_cmd(
                BrokerCmd::RegisterConn {
                    conn_id: i,
                    url_room: Some("FULL".into()),
                    outbound: tx,
                },
                t0,
            );
            broker.handle_cmd(
                BrokerCmd::ClientPacket {
                    conn_id: i,
                    bytes: ClientMsg::Join {
                        callsign: encode_ascii_fixed(&format!("P{i}")),
                        room_code: encode_ascii_fixed("FULL"),
                        faction_pref: FACTION_AUTO,
                        class_id: 1, // Heavy
                    }
                    .encode(),
                },
                t0,
            );
            rxs.push(rx);
        }
        assert_eq!(broker.rooms["FULL"].players.len(), MAX_PLAYERS_PER_ROOM);
        let van_cnt = broker.rooms["FULL"]
            .players
            .iter()
            .filter(|p| p.faction == FACTION_VANGUARD)
            .count();
        let dom_cnt = broker.rooms["FULL"]
            .players
            .iter()
            .filter(|p| p.faction == FACTION_DOMINION)
            .count();
        assert_eq!(van_cnt, 8);
        assert_eq!(dom_cnt, 8);

        // 17th player receives ERR_ROOM_FULL
        let (tx17, rx17) = mpsc::sync_channel(16);
        broker.handle_cmd(
            BrokerCmd::RegisterConn {
                conn_id: 17,
                url_room: Some("FULL".into()),
                outbound: tx17,
            },
            t0,
        );
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 17,
                bytes: ClientMsg::Join {
                    callsign: encode_ascii_fixed("EXTRA"),
                    room_code: encode_ascii_fixed("FULL"),
                    faction_pref: FACTION_AUTO,
                    class_id: 0,
                }
                .encode(),
            },
            t0,
        );
        let m17 = drain_msgs(&rx17);
        assert!(m17.iter().any(|m| matches!(
            m,
            ServerMsg::Error {
                code: ERR_ROOM_FULL,
                ..
            }
        )));

        // Friendly fire between two Vanguard players (conn 1 and conn 3) must be ignored
        let p1_id = broker.rooms["FULL"].players[0].player_id;
        let p3_id = broker.rooms["FULL"].players[2].player_id;
        assert_eq!(broker.rooms["FULL"].players[0].faction, FACTION_VANGUARD);
        assert_eq!(broker.rooms["FULL"].players[2].faction, FACTION_VANGUARD);
        let before_hp = broker.rooms["FULL"].players[2].hp;
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::DamageClaim {
                    target_player_id: p3_id,
                    damage: 50,
                    headshot: false,
                    weapon_kind: 0,
                }
                .encode(),
            },
            t0,
        );
        assert_eq!(broker.rooms["FULL"].players[2].hp, before_hp);

        // Self-damage must be ignored
        let p1_hp = broker.rooms["FULL"].players[0].hp;
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::DamageClaim {
                    target_player_id: p1_id,
                    damage: 50,
                    headshot: false,
                    weapon_kind: 0,
                }
                .encode(),
            },
            t0,
        );
        assert_eq!(broker.rooms["FULL"].players[0].hp, p1_hp);

        // Majority CP bleed: flip CP 1 and CP 2 to Vanguard (3 of 4 CPs -> Dominion bleeds)
        {
            let room = broker.rooms.get_mut("FULL").unwrap();
            room.cps[1].owner = FACTION_VANGUARD;
            room.cps[1].progress = 1.0;
            room.cps[2].owner = FACTION_VANGUARD;
            room.cps[2].progress = 1.0;
        }
        let dom_before = broker.rooms["FULL"].dominion_tickets;
        for step in 1..=60 {
            broker.tick(t0 + Duration::from_millis(step * 50));
        }
        assert!(
            broker.rooms["FULL"].dominion_tickets < dom_before,
            "majority Vanguard CPs must bleed Dominion tickets"
        );
    }

    #[test]
    fn intermission_map_config_ready_launch_and_spawn_map_lock_enforced() {
        let cfg = BrokerConfig {
            rematch_sec: 15.0,
            ..BrokerConfig::default()
        };
        let mut broker = BrokerState::new(cfg);
        let t0 = Instant::now();

        let created = broker
            .create_room_inner(
                RoomCreateParams {
                    code: Some("INTR".into()),
                    seed: Some(42),
                    biome: Some(0),
                    archetype: Some(0),
                    density: Some(1),
                    map_size: Some(1),
                    weather: Some(0),
                },
                t0,
            )
            .expect("create room");
        assert_eq!(created.seed, 42);

        let (tx1, rx1) = mpsc::sync_channel(128);
        let (tx2, rx2) = mpsc::sync_channel(128);
        for (cid, tx, name) in [(1, tx1, "ALPHA"), (2, tx2, "BRAVO")] {
            broker.handle_cmd(
                BrokerCmd::RegisterConn {
                    conn_id: cid,
                    url_room: Some("INTR".into()),
                    outbound: tx,
                },
                t0,
            );
            broker.handle_cmd(
                BrokerCmd::ClientPacket {
                    conn_id: cid,
                    bytes: ClientMsg::Join {
                        callsign: encode_ascii_fixed(name),
                        room_code: encode_ascii_fixed("INTR"),
                        faction_pref: FACTION_AUTO,
                        class_id: 0,
                    }
                    .encode(),
                },
                t0,
            );
        }
        let m1_init = drain_msgs(&rx1);
        let m2_init = drain_msgs(&rx2);
        // On join before anyone spawns into combat, map_locked is false!
        assert!(m1_init.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                map_locked: false,
                seed: 42,
                ..
            }
        )));
        assert!(m2_init.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                map_locked: false,
                ..
            }
        )));

        // 1. Pre-spawn RoomConfigReq SUCCEEDS before anyone spawns
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::RoomConfigReq {
                    seed: 100,
                    biome: 1,
                    archetype: 2,
                    density: 0,
                    map_size: 0,
                    weather: 2,
                }
                .encode(),
            },
            t0,
        );
        let pre1 = drain_msgs(&rx1);
        let pre2 = drain_msgs(&rx2);
        assert!(pre1.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                seed: 100,
                biome: 1,
                archetype: 2,
                density: 0,
                map_size: 0,
                weather: 2,
                map_locked: false,
                ..
            }
        )));
        assert!(pre2.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                seed: 100,
                biome: 1,
                map_locked: false,
                ..
            }
        )));
        assert_eq!(broker.rooms["INTR"].cp_count, 4);
        assert_eq!(broker.rooms["INTR"].vanguard_tickets, 150);

        // 2. Player 1 spawns into active combat (PlayerState with STATE_ALIVE) -> map LOCKS!
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::PlayerState {
                    seq: 1,
                    pos: [10.0, 2.0, -5.0],
                    vel: [0.0; 3],
                    yaw: 0.0,
                    pitch: 0.0,
                    state_flags: STATE_ALIVE,
                    class_id: 0,
                    hp: 100,
                    shield: 50,
                    vehicle_kind: VEHICLE_FOOT,
                    anim_phase: 0,
                }
                .encode(),
            },
            t0,
        );
        let lock1 = drain_msgs(&rx1);
        let lock2 = drain_msgs(&rx2);
        assert!(lock1.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                map_locked: true,
                ..
            }
        )));
        assert!(lock2.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                map_locked: true,
                ..
            }
        )));

        // 3. Mid-match RoomConfigReq is REJECTED with ERR_MAP_LOCKED
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 2,
                bytes: ClientMsg::RoomConfigReq {
                    seed: 999,
                    biome: 4,
                    archetype: 4,
                    density: 2,
                    map_size: 2,
                    weather: 4,
                }
                .encode(),
            },
            t0,
        );
        let rej = drain_msgs(&rx2);
        assert!(rej.iter().any(|m| matches!(
            m,
            ServerMsg::Error {
                code: ERR_MAP_LOCKED,
                message,
            } if decode_ascii_str(message) == "MAP LOCKED // MATCH IN PROGRESS"
        )));
        assert_eq!(broker.rooms["INTR"].seed, 100);
        let _ = drain_msgs(&rx1);

        // 4. Match ends -> enters 15s Intermission, unlocks map_locked = false, proposes seed + 1
        broker.rooms.get_mut("INTR").unwrap().dominion_tickets = 0;
        broker.tick(t0 + Duration::from_millis(50));
        assert_eq!(broker.rooms["INTR"].match_phase, MATCH_PHASE_VANGUARD_WIN);
        assert!(!broker.rooms["INTR"].map_locked);
        let int1 = drain_msgs(&rx1);
        let int2 = drain_msgs(&rx2);
        assert!(int1.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                seed: 101,
                map_locked: false,
                intermission_secs: 15,
                ready_count: 0,
                total_players: 2,
                ..
            }
        )));
        assert!(int2.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                seed: 101,
                map_locked: false,
                intermission_secs: 15,
                ..
            }
        )));

        // 5. During Intermission, Player 2 updates next-round map -> propagates to BOTH peers!
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 2,
                bytes: ClientMsg::RoomConfigReq {
                    seed: 777,
                    biome: 3,
                    archetype: 4,
                    density: 1,
                    map_size: 2,
                    weather: 1,
                }
                .encode(),
            },
            t0 + Duration::from_millis(100),
        );
        let upd1 = drain_msgs(&rx1);
        let upd2 = drain_msgs(&rx2);
        for msgs in [&upd1, &upd2] {
            assert!(msgs.iter().any(|m| matches!(
                m,
                ServerMsg::RoomConfigState {
                    seed: 777,
                    biome: 3,
                    archetype: 4,
                    density: 1,
                    map_size: 2,
                    weather: 1,
                    map_locked: false,
                    ..
                }
            )));
        }

        // 6. Player 1 marks READY (1/2) -> does not launch yet, broadcasts ready_count = 1
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::IntermissionReady { ready: true }.encode(),
            },
            t0 + Duration::from_millis(150),
        );
        let rdy1 = drain_msgs(&rx1);
        let _ = drain_msgs(&rx2);
        assert!(rdy1.iter().any(|m| matches!(
            m,
            ServerMsg::RoomConfigState {
                ready_count: 1,
                total_players: 2,
                ..
            }
        )));
        assert_eq!(broker.rooms["INTR"].match_phase, MATCH_PHASE_VANGUARD_WIN);

        // 7. Player 2 marks READY (2/2) -> launches next round IMMEDIATELY with chosen config!
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 2,
                bytes: ClientMsg::IntermissionReady { ready: true }.encode(),
            },
            t0 + Duration::from_millis(200),
        );
        let go1 = drain_msgs(&rx1);
        let go2 = drain_msgs(&rx2);
        for msgs in [&go1, &go2] {
            assert!(msgs.iter().any(|m| matches!(
                m,
                ServerMsg::MatchReset {
                    new_seed: 777,
                    biome: 3,
                    archetype: 4,
                    density: 1,
                    map_size: 2,
                    weather: 1,
                    winner_faction: FACTION_VANGUARD,
                }
            )));
            assert!(msgs.iter().any(|m| matches!(
                m,
                ServerMsg::RoomConfigState {
                    seed: 777,
                    map_locked: true,
                    intermission_secs: 0,
                    ..
                }
            )));
        }
        assert_eq!(broker.rooms["INTR"].match_phase, MATCH_PHASE_PLAYING);
        assert!(broker.rooms["INTR"].map_locked);
        assert_eq!(broker.rooms["INTR"].cp_count, 7);
        assert_eq!(broker.rooms["INTR"].vanguard_tickets, 260);
        assert_eq!(broker.rooms["INTR"].dominion_tickets, 260);
    }

    #[test]
    fn side_switching_works_mid_match_and_intermission_with_cooldown_and_balance() {
        let mut broker = BrokerState::new(BrokerConfig::default());
        let t0 = Instant::now();

        broker
            .create_room_inner(
                RoomCreateParams {
                    code: Some("SIDE".into()),
                    ..RoomCreateParams::default()
                },
                t0,
            )
            .expect("create room");

        // Join 2 friends (conn 1 Vanguard Aegis(6), conn 2 Dominion Trooper(0))
        let mut rxs = Vec::new();
        for (cid, name, cls) in [(1u64, "P1", 6u8), (2u64, "P2", 0u8)] {
            let (tx, rx) = mpsc::sync_channel(128);
            broker.handle_cmd(
                BrokerCmd::RegisterConn {
                    conn_id: cid,
                    url_room: Some("SIDE".into()),
                    outbound: tx,
                },
                t0,
            );
            broker.handle_cmd(
                BrokerCmd::ClientPacket {
                    conn_id: cid,
                    bytes: ClientMsg::Join {
                        callsign: encode_ascii_fixed(name),
                        room_code: encode_ascii_fixed("SIDE"),
                        faction_pref: FACTION_AUTO,
                        class_id: cls,
                    }
                    .encode(),
                },
                t0,
            );
            let _ = drain_msgs(&rx);
            rxs.push(rx);
        }

        // Spawn Player 1 into active match so map is LOCKED
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::PlayerState {
                    seq: 1,
                    pos: [12.0, 2.0, -8.0],
                    vel: [0.0; 3],
                    yaw: 0.0,
                    pitch: 0.0,
                    state_flags: STATE_ALIVE,
                    class_id: 6,
                    hp: 135,
                    shield: 112,
                    vehicle_kind: VEHICLE_FOOT,
                    anim_phase: 0,
                }
                .encode(),
            },
            t0,
        );
        assert!(broker.rooms["SIDE"].map_locked);
        let _ = drain_msgs(&rxs[0]);
        let _ = drain_msgs(&rxs[1]);

        let van_tickets_before = broker.rooms["SIDE"].vanguard_tickets;
        let dom_tickets_before = broker.rooms["SIDE"].dominion_tickets;

        // 1. Mid-match side switch SUCCEEDS even while map is locked!
        //    Small room (<= 4 players) allows 2 friends to freely team up (both Dominion)!
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::SwitchSideReq {
                    target_faction: FACTION_DOMINION,
                }
                .encode(),
            },
            t0 + Duration::from_secs(1),
        );
        let s1 = drain_msgs(&rxs[0]);
        let s2 = drain_msgs(&rxs[1]);
        let p1_id = broker.rooms["SIDE"].players[0].player_id;
        assert!(s1.iter().any(|m| matches!(
            m,
            ServerMsg::SideChanged {
                player_id,
                new_faction: FACTION_DOMINION,
            } if *player_id == p1_id
        )));
        assert!(s2.iter().any(|m| matches!(
            m,
            ServerMsg::SideChanged {
                player_id,
                new_faction: FACTION_DOMINION,
            } if *player_id == p1_id
        )));
        // Clean respawn reset (anti-teleport-backstab), no death/ticket penalty, Aegis(6)->Infiltrator(5)
        let p1 = &broker.rooms["SIDE"].players[0];
        assert_eq!(p1.faction, FACTION_DOMINION);
        assert!(!p1.alive, "mid-match switch must force clean respawn");
        assert_eq!(p1.hp, 0.0);
        assert_eq!(p1.shield, 0.0);
        assert_eq!(p1.respawn_timer, 0.0);
        assert_eq!(p1.deaths, 0);
        assert_eq!(p1.class_id, 5);
        assert_eq!(broker.rooms["SIDE"].vanguard_tickets, van_tickets_before);
        assert_eq!(broker.rooms["SIDE"].dominion_tickets, dom_tickets_before);

        // 2. Immediate second switch within 4.0s cooldown is REJECTED with ERR_RATE_LIMITED
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::SwitchSideReq {
                    target_faction: FACTION_VANGUARD,
                }
                .encode(),
            },
            t0 + Duration::from_secs(3),
        );
        let cd_msgs = drain_msgs(&rxs[0]);
        assert!(cd_msgs.iter().any(|m| matches!(
            m,
            ServerMsg::Error {
                code: ERR_RATE_LIMITED,
                message,
            } if decode_ascii_str(message) == "SIDE SWITCH COOLDOWN"
        )));
        assert_eq!(broker.rooms["SIDE"].players[0].faction, FACTION_DOMINION);

        // 3. After 4.0s cooldown elapses, switching back to Vanguard SUCCEEDS
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::SwitchSideReq {
                    target_faction: FACTION_VANGUARD,
                }
                .encode(),
            },
            t0 + Duration::from_secs(6),
        );
        let ok_msgs = drain_msgs(&rxs[0]);
        assert!(ok_msgs.iter().any(|m| matches!(
            m,
            ServerMsg::SideChanged {
                new_faction: FACTION_VANGUARD,
                ..
            }
        )));
        assert_eq!(broker.rooms["SIDE"].players[0].faction, FACTION_VANGUARD);
        assert_eq!(broker.rooms["SIDE"].players[0].class_id, 6);

        // 4. Add 4 more players (total 6 -> 3 Vanguard vs 3 Dominion) to test >4 balance rule
        for cid in 3..=6u64 {
            let (tx, rx) = mpsc::sync_channel(128);
            broker.handle_cmd(
                BrokerCmd::RegisterConn {
                    conn_id: cid,
                    url_room: Some("SIDE".into()),
                    outbound: tx,
                },
                t0 + Duration::from_secs(6),
            );
            broker.handle_cmd(
                BrokerCmd::ClientPacket {
                    conn_id: cid,
                    bytes: ClientMsg::Join {
                        callsign: encode_ascii_fixed(&format!("P{cid}")),
                        room_code: encode_ascii_fixed("SIDE"),
                        faction_pref: FACTION_AUTO,
                        class_id: 0,
                    }
                    .encode(),
                },
                t0 + Duration::from_secs(6),
            );
            let _ = drain_msgs(&rx);
            rxs.push(rx);
        }
        // Currently 3 Van / 3 Dom. One Dom player switching to Van (target=3 <= other=3+1) -> 4 Van / 2 Dom: ALLOWED!
        let dom_conn = broker.rooms["SIDE"]
            .players
            .iter()
            .find(|p| p.faction == FACTION_DOMINION)
            .unwrap()
            .conn_id;
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: dom_conn,
                bytes: ClientMsg::SwitchSideReq {
                    target_faction: FACTION_VANGUARD,
                }
                .encode(),
            },
            t0 + Duration::from_secs(11),
        );
        let van_cnt = broker.rooms["SIDE"]
            .players
            .iter()
            .filter(|p| p.faction == FACTION_VANGUARD)
            .count();
        assert_eq!(van_cnt, 4);

        // Now 4 Van / 2 Dom: another Dom player trying to switch to Van (target=4 > other=2+1) -> REJECTED!
        let dom_conn2 = broker.rooms["SIDE"]
            .players
            .iter()
            .find(|p| p.faction == FACTION_DOMINION)
            .unwrap()
            .conn_id;
        let _ = drain_msgs(&rxs[(dom_conn2 - 1) as usize]);
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: dom_conn2,
                bytes: ClientMsg::SwitchSideReq {
                    target_faction: FACTION_VANGUARD,
                }
                .encode(),
            },
            t0 + Duration::from_secs(11),
        );
        let bal_msgs = drain_msgs(&rxs[(dom_conn2 - 1) as usize]);
        assert!(bal_msgs.iter().any(|m| matches!(
            m,
            ServerMsg::Error {
                code: ERR_TEAM_FULL,
                message,
            } if decode_ascii_str(message) == "TEAM FULL // BALANCE LOCK"
        )));

        // 5. Intermission side switching SUCCEEDS cleanly (e.g. a Vanguard player moves to Dominion)
        broker.rooms.get_mut("SIDE").unwrap().dominion_tickets = 0;
        broker.tick(t0 + Duration::from_secs(12));
        assert_eq!(broker.rooms["SIDE"].match_phase, MATCH_PHASE_VANGUARD_WIN);
        let _ = drain_msgs(&rxs[0]);
        broker.handle_cmd(
            BrokerCmd::ClientPacket {
                conn_id: 1,
                bytes: ClientMsg::SwitchSideReq {
                    target_faction: FACTION_DOMINION,
                }
                .encode(),
            },
            t0 + Duration::from_secs(13),
        );
        let int_sw = drain_msgs(&rxs[0]);
        assert!(int_sw.iter().any(|m| matches!(
            m,
            ServerMsg::SideChanged {
                new_faction: FACTION_DOMINION,
                ..
            }
        )));
        assert_eq!(broker.rooms["SIDE"].players[0].faction, FACTION_DOMINION);
    }
}
