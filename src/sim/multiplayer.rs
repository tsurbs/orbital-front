//! Client-side multiplayer simulation bridge, 20 Hz snapshot interpolation/extrapolation,
//! remote player/vehicle rendering, authoritative combat/CP/ticket sync, and Online Lobby logic.
//!
//! Completely dormant in Solo play (zero hot-loop overhead, zero per-frame heap allocations).

use crate::math::{Mat4, PI, Quat, QuatExt, TAU, Vec2, Vec3, clamp, lerp, world_to_screen};
use crate::net::protocol::{
    CALLSIGN_LEN, ClientMsg, FACTION_AUTO, FACTION_DOMINION, FACTION_VANGUARD,
    MATCH_PHASE_DOMINION_WIN, MATCH_PHASE_VANGUARD_WIN, ROOM_CODE_LEN, RemotePlayerSnap,
    STATE_ALIVE, STATE_CLOAKED, STATE_CROUCH_OR_DASH, STATE_FIRING, STATE_JETPACK,
    STATE_RIOT_SHIELD, STATE_SPRINTING, ServerMsg, VEHICLE_FOOT, VEHICLE_HOVER_TANK,
    VEHICLE_STARFIGHTER, chat_preset_text, decode_ascii_str, encode_ascii_fixed,
};
use crate::net::{
    DEFAULT_SERVER_URL, LobbyEvent, NetClient, NetEvent, RoomCreateParams, build_ws_room_url,
    ws_to_http_url,
};
use crate::platform::{HapticCue, PendingHaptics};
use crate::sim::combat::{hit_confirm_pitch, spatialize_cue};
use crate::terrain_math::{
    BiomeId, BuildingDensity, IndoorLayoutKind, MapArchetype, MapOverrides, MapSize, WeatherKind,
};
use crate::types::{
    AudioCue, DeathAttribution, Faction, GamePhase, HudState, InfantryClass, KillFeedEntry,
    LobbyHudState, LobbyRoomRow, MeshId, MpRoomConfig, MpRosterRow, PointLight, RadarBlip,
    RadarBlipKind, RemoteNametag, RenderInstance, RespawnMapDot, ScorePopup, SoundEvent,
};
use crate::world::{
    HoverTank, PilotKind, Projectile, ProjectileKind, ProjectileSource, Trooper, World,
};

/// Render delay behind newest snapshot for butter-smooth 20 Hz interpolation (`80 ms`).
pub const INTERP_DELAY_SEC: f32 = 0.080;
/// Maximum linear velocity extrapolation window when a snapshot arrives late (`120 ms`).
pub const MAX_EXTRAP_SEC: f32 = 0.120;
const SNAP_RING_LEN: usize = 4;
const LOBBY_AUTO_REFRESH_SEC: f32 = 5.0;

#[inline]
pub fn wire_to_faction(f: u8) -> Faction {
    match f {
        FACTION_VANGUARD => Faction::Vanguard,
        FACTION_DOMINION => Faction::Dominion,
        _ => Faction::Neutral,
    }
}

#[inline]
pub const fn faction_to_wire(f: Faction) -> u8 {
    match f {
        Faction::Vanguard => FACTION_VANGUARD,
        Faction::Dominion => FACTION_DOMINION,
        Faction::Neutral => 2,
    }
}

#[inline]
pub const fn class_to_wire(c: InfantryClass) -> u8 {
    match c {
        InfantryClass::Trooper => 0,
        InfantryClass::Heavy => 1,
        InfantryClass::Marksman => 2,
        InfantryClass::Engineer => 3,
        InfantryClass::Jet => 4,
        InfantryClass::Infiltrator => 5,
        InfantryClass::Aegis => 6,
    }
}

#[inline]
pub const fn wire_to_class(id: u8) -> InfantryClass {
    match id {
        1 => InfantryClass::Heavy,
        2 => InfantryClass::Marksman,
        3 => InfantryClass::Engineer,
        4 => InfantryClass::Jet,
        5 => InfantryClass::Infiltrator,
        6 => InfantryClass::Aegis,
        _ => InfantryClass::Trooper,
    }
}

#[inline]
pub fn wrap_angle_rad(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

/// Shortest-arc angular interpolation in radians.
#[inline]
pub fn lerp_angle_rad(a: f32, b: f32, t: f32) -> f32 {
    let diff = wrap_angle_rad(b - a);
    wrap_angle_rad(a + diff * clamp(t, 0.0, 1.0))
}

#[inline(never)]
pub fn wire_map_overrides(
    biome: u8,
    archetype: u8,
    density: u8,
    map_size: u8,
    weather: u8,
    assigned_faction: u8,
) -> MapOverrides {
    let size = MapSize::ALL[(map_size as usize).min(MapSize::ALL.len() - 1)];
    let cp_count = match map_size {
        0 => 4,
        2 => 7,
        _ => 5,
    };
    let dens = BuildingDensity::ALL[(density as usize).min(BuildingDensity::ALL.len() - 1)];
    MapOverrides {
        biome: Some(BiomeId::ALL[(biome as usize).min(BiomeId::ALL.len() - 1)]),
        archetype: Some(MapArchetype::ALL[(archetype as usize).min(MapArchetype::ALL.len() - 1)]),
        indoor_layout: if dens.is_indoor() {
            Some(IndoorLayoutKind::ALL[(archetype as usize).min(IndoorLayoutKind::ALL.len() - 1)])
        } else {
            None
        },
        weather: Some(WeatherKind::ALL[(weather as usize).min(WeatherKind::ALL.len() - 1)]),
        building_density: Some(dens),
        map_size: Some(size),
        cp_count: Some(cp_count),
        player_faction: Some(if assigned_faction == FACTION_DOMINION {
            Faction::Dominion
        } else {
            Faction::Vanguard
        }),
        ..MapOverrides::default()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WelcomeWorldSync {
    pub seed: u64,
    pub biome: u8,
    pub archetype: u8,
    pub density: u8,
    pub map_size: u8,
    pub weather: u8,
    pub assigned_faction: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MatchResetSync {
    pub new_seed: u32,
    pub biome: u8,
    pub archetype: u8,
    pub density: u8,
    pub map_size: u8,
    pub weather: u8,
    pub winner_faction: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RemoteSnapSample {
    pub recv_time: f32,
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub state_flags: u16,
    pub vehicle_kind: u8,
    pub anim_phase: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct RemoteRenderPose {
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub state_flags: u16,
    pub vehicle_kind: u8,
    pub anim_phase: u8,
}

/// Interpolated remote human player with fixed-size 4-snapshot ring buffer (zero heap allocs).
#[derive(Debug, Clone)]
pub struct RemotePlayerInterp {
    pub player_id: u16,
    pub callsign: [u8; CALLSIGN_LEN],
    pub faction: Faction,
    pub class: InfantryClass,
    pub alive: bool,
    pub hp: u16,
    pub max_hp: u16,
    pub shield: u16,
    pub max_shield: u16,
    pub kills: u16,
    pub deaths: u16,
    pub score: u32,
    pub ping_ms: u16,
    pub walk_phase: f32,
    pub legs_yaw: f32,
    pub muzzle_flash: f32,
    pub hit_flash: f32,
    pub last_seen_sec: f32,
    pub last_weapon_kind: Option<u8>,
    samples: [RemoteSnapSample; SNAP_RING_LEN],
    sample_count: u8,
    write_idx: u8,
}

impl RemotePlayerInterp {
    pub fn from_snap(snap: &RemotePlayerSnap, recv_time: f32) -> Self {
        let mut s = Self {
            player_id: snap.player_id,
            callsign: snap.callsign,
            faction: wire_to_faction(snap.faction),
            class: wire_to_class(snap.class_id),
            alive: (snap.state_flags & STATE_ALIVE) != 0,
            hp: snap.hp,
            max_hp: snap.max_hp.max(1),
            shield: snap.shield,
            max_shield: snap.max_shield,
            kills: snap.kills,
            deaths: snap.deaths,
            score: snap.score,
            ping_ms: snap.ping_ms,
            walk_phase: 0.0,
            legs_yaw: snap.yaw,
            muzzle_flash: 0.0,
            hit_flash: 0.0,
            last_seen_sec: recv_time,
            last_weapon_kind: None,
            samples: [RemoteSnapSample::default(); SNAP_RING_LEN],
            sample_count: 0,
            write_idx: 0,
        };
        s.push_snap(snap, recv_time);
        s
    }

    pub fn push_snap(&mut self, snap: &RemotePlayerSnap, recv_time: f32) {
        self.callsign = snap.callsign;
        self.faction = wire_to_faction(snap.faction);
        self.class = wire_to_class(snap.class_id);
        let was_alive = self.alive;
        self.alive = (snap.state_flags & STATE_ALIVE) != 0;
        if snap.hp < self.hp || snap.shield < self.shield {
            self.hit_flash = 0.20;
        }
        self.hp = snap.hp;
        self.max_hp = snap.max_hp.max(1);
        self.shield = snap.shield;
        self.max_shield = snap.max_shield;
        self.kills = snap.kills;
        self.deaths = snap.deaths;
        self.score = snap.score;
        self.ping_ms = snap.ping_ms;
        self.last_seen_sec = recv_time;
        if (snap.state_flags & STATE_FIRING) != 0 {
            self.muzzle_flash = 0.07;
        }

        let sample = RemoteSnapSample {
            recv_time,
            pos: Vec3::from_array(snap.pos),
            vel: Vec3::from_array(snap.vel),
            yaw: snap.yaw,
            pitch: snap.pitch,
            state_flags: snap.state_flags,
            vehicle_kind: snap.vehicle_kind.min(2),
            anim_phase: snap.anim_phase,
        };
        // Reset interpolation ring on respawn/teleport (> 40m jump) to avoid smearing across map
        let teleported = self.sample_count > 0 && {
            let prev_idx = (self.write_idx as usize + SNAP_RING_LEN - 1) % SNAP_RING_LEN;
            self.samples[prev_idx].pos.distance_squared(sample.pos) > 1600.0
                || (!was_alive && self.alive)
        };
        if teleported {
            self.sample_count = 0;
            self.write_idx = 0;
        }
        self.samples[self.write_idx as usize] = sample;
        self.write_idx = ((self.write_idx as usize + 1) % SNAP_RING_LEN) as u8;
        if (self.sample_count as usize) < SNAP_RING_LEN {
            self.sample_count += 1;
        }
    }

    pub fn step_visual_timers(&mut self, dt: f32, now_sec: f32) {
        self.muzzle_flash = (self.muzzle_flash - dt).max(0.0);
        self.hit_flash = (self.hit_flash - dt).max(0.0);
        let pose = self.sample_pose(now_sec);
        let hspd = Vec2::new(pose.vel.x, pose.vel.z).length();
        if pose.vehicle_kind == VEHICLE_FOOT && hspd > 0.35 {
            self.walk_phase += hspd * dt * 1.15;
            let move_yaw = (-pose.vel.x).atan2(-pose.vel.z);
            let rel = wrap_angle_rad(move_yaw - pose.yaw);
            let target_legs = pose.yaw + clamp(rel, -0.95, 0.95);
            self.legs_yaw = lerp_angle_rad(self.legs_yaw, target_legs, clamp(dt * 11.0, 0.0, 1.0));
        } else {
            self.legs_yaw = lerp_angle_rad(self.legs_yaw, pose.yaw, clamp(dt * 10.0, 0.0, 1.0));
        }
    }

    /// Evaluates smoothly interpolated pose at `now_sec - 80 ms`, with bounded `<= 120 ms`
    /// linear velocity extrapolation if packets are momentarily delayed.
    pub fn sample_pose(&self, now_sec: f32) -> RemoteRenderPose {
        let n = (self.sample_count as usize).min(SNAP_RING_LEN);
        if n == 0 {
            return RemoteRenderPose {
                pos: Vec3::ZERO,
                vel: Vec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                state_flags: 0,
                vehicle_kind: VEHICLE_FOOT,
                anim_phase: 0,
            };
        }

        // Gather chronological order on the stack (max 4 entries)
        let oldest = if n < SNAP_RING_LEN {
            0
        } else {
            self.write_idx as usize % SNAP_RING_LEN
        };
        let get = |k: usize| -> &RemoteSnapSample { &self.samples[(oldest + k) % SNAP_RING_LEN] };

        let render_t = now_sec - INTERP_DELAY_SEC;
        let first = get(0);
        if n == 1 || render_t <= first.recv_time {
            return RemoteRenderPose {
                pos: first.pos,
                vel: first.vel,
                yaw: first.yaw,
                pitch: first.pitch,
                state_flags: first.state_flags,
                vehicle_kind: first.vehicle_kind,
                anim_phase: first.anim_phase,
            };
        }

        let last = get(n - 1);
        if render_t >= last.recv_time {
            let extrap_dt = (render_t - last.recv_time).min(MAX_EXTRAP_SEC);
            return RemoteRenderPose {
                pos: last.pos + last.vel * extrap_dt,
                vel: last.vel,
                yaw: last.yaw,
                pitch: last.pitch,
                state_flags: last.state_flags,
                vehicle_kind: last.vehicle_kind,
                anim_phase: last.anim_phase,
            };
        }

        // Find bracketing samples a.recv_time <= render_t <= b.recv_time
        for k in 0..(n - 1) {
            let a = get(k);
            let b = get(k + 1);
            if render_t >= a.recv_time && render_t <= b.recv_time {
                let span = (b.recv_time - a.recv_time).max(1e-4);
                let alpha = clamp((render_t - a.recv_time) / span, 0.0, 1.0);
                return RemoteRenderPose {
                    pos: a.pos.lerp(b.pos, alpha),
                    vel: a.vel.lerp(b.vel, alpha),
                    yaw: lerp_angle_rad(a.yaw, b.yaw, alpha),
                    pitch: lerp(a.pitch, b.pitch, alpha),
                    state_flags: b.state_flags,
                    vehicle_kind: b.vehicle_kind,
                    anim_phase: b.anim_phase,
                };
            }
        }

        RemoteRenderPose {
            pos: last.pos,
            vel: last.vel,
            yaw: last.yaw,
            pitch: last.pitch,
            state_flags: last.state_flags,
            vehicle_kind: last.vehicle_kind,
            anim_phase: last.anim_phase,
        }
    }

    pub fn health_frac(&self) -> f32 {
        clamp(self.hp as f32 / (self.max_hp.max(1) as f32), 0.0, 1.0)
    }

    pub fn is_cloaked(&self, now_sec: f32) -> bool {
        let p = self.sample_pose(now_sec);
        p.vehicle_kind == VEHICLE_FOOT && (p.state_flags & STATE_CLOAKED) != 0
    }
}

/// Callback bundle passed from `Simulation` into `MultiplayerSession` inbound processing.
pub struct MpSimHooks<'a> {
    pub world: &'a mut World,
    pub game_phase: &'a mut GamePhase,
    pub vanguard_tickets: &'a mut i32,
    pub dominion_tickets: &'a mut i32,
    pub player_kills: &'a mut u32,
    pub player_score: &'a mut u32,
    pub hit_marker: &'a mut f32,
    pub kill_marker: &'a mut f32,
    pub damage_flash: &'a mut f32,
    pub kill_feed: &'a mut Vec<KillFeedEntry>,
    pub damage_sources: &'a mut Vec<crate::sim::DamageSource>,
    pub score_popups: &'a mut Vec<ScorePopup>,
    pub listener_pos: Vec3,
    pub listener_right: Vec3,
    pub sounds: &'a mut Vec<AudioCue>,
    pub pending_haptic: &'a mut PendingHaptics,
    pub death_info: &'a mut DeathAttribution,
}

#[inline(never)]
fn remote_killer_cause_parts(remote: &RemotePlayerInterp, now_sec: f32) -> [&'static str; 3] {
    let pose = remote.sample_pose(now_sec);
    let fac = remote.faction;
    let unit = match pose.vehicle_kind {
        VEHICLE_STARFIGHTER => "STARFIGHTER",
        VEHICLE_HOVER_TANK => "HOVER TANK",
        _ => {
            if remote.last_weapon_kind == Some(3) {
                return ["LONGSHOT RIFLE", "", ""];
            }
            crate::sim::shields::class_display_name(fac, remote.class)
        }
    };
    if fac == Faction::Neutral {
        [unit, "", ""]
    } else {
        [fac.name(), " ", unit]
    }
}

/// Resolves default uppercase ASCII callsign from `$USER` or fallback `PILOT-XXXX`.
#[inline(never)]
pub fn default_callsign(override_name: Option<&str>) -> [u8; CALLSIGN_LEN] {
    if let Some(name) = override_name {
        let enc = encode_ascii_fixed::<CALLSIGN_LEN>(name);
        if enc[0] != 0 {
            return enc;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Ok(user) = std::env::var("USER") {
        let enc = encode_ascii_fixed::<CALLSIGN_LEN>(&user);
        if enc[0] != 0 {
            return enc;
        }
    }
    encode_ascii_fixed::<CALLSIGN_LEN>("PILOT-01")
}

/// Stateful multiplayer session embedded inside `Simulation` (dormant in Solo play).
pub struct MultiplayerSession {
    pub net: NetClient,
    pub server_url: String,
    pub http_url: String,
    pub callsign: [u8; CALLSIGN_LEN],
    pub faction_pref: u8,
    pub mp_no_bots: bool,
    pub active: bool,
    pub joined: bool,
    pub local_player_id: u16,
    pub room_code: [u8; ROOM_CODE_LEN],
    pub assigned_faction: u8,
    pub tick_rate_hz: u8,
    pub remotes: Vec<RemotePlayerInterp>,
    pub roster: Vec<MpRosterRow>,
    pub room_config: MpRoomConfig,
    pub notice_text: [u8; 48],
    pub notice_is_error: bool,
    pub notice_timer: f32,
    pub lobby: LobbyHudState,
    pub pending_welcome: Option<WelcomeWorldSync>,
    pub pending_match_reset: Option<MatchResetSync>,
    pub pending_side_change: Option<Faction>,
    pub mp_time: f32,
    state_send_accum: f32,
    cp_send_accum: f32,
    lobby_refresh_accum: f32,
    state_seq: u32,
    fire_seq: u32,
    chat_preset_cursor: u8,
    pending_host_join: bool,
    ev_buf: Vec<NetEvent>,
    lobby_ev_buf: Vec<LobbyEvent>,
}

impl Default for MultiplayerSession {
    fn default() -> Self {
        Self::new(DEFAULT_SERVER_URL, None, false)
    }
}

impl MultiplayerSession {
    #[inline(never)]
    pub fn new(server_url: &str, player_name: Option<&str>, mp_no_bots: bool) -> Self {
        let clean_server = if server_url.trim().is_empty() {
            DEFAULT_SERVER_URL.to_string()
        } else {
            server_url.trim().to_string()
        };
        let http_url = ws_to_http_url(&clean_server);
        let callsign = default_callsign(player_name);
        let mut lobby = LobbyHudState {
            callsign,
            faction_pref: FACTION_AUTO,
            ..LobbyHudState::default()
        };
        lobby.status_text = encode_ascii_fixed("READY // SELECT PLAY MODE");
        Self {
            net: NetClient::new(),
            server_url: clean_server,
            http_url,
            callsign,
            faction_pref: FACTION_AUTO,
            mp_no_bots,
            active: false,
            joined: false,
            local_player_id: 0,
            room_code: [0; ROOM_CODE_LEN],
            assigned_faction: FACTION_VANGUARD,
            tick_rate_hz: 20,
            remotes: Vec::with_capacity(16),
            roster: Vec::with_capacity(16),
            room_config: MpRoomConfig::default(),
            notice_text: [0; 48],
            notice_is_error: false,
            notice_timer: 0.0,
            lobby,
            pending_welcome: None,
            pending_match_reset: None,
            pending_side_change: None,
            mp_time: 0.0,
            state_send_accum: 0.0,
            cp_send_accum: 0.0,
            lobby_refresh_accum: 0.0,
            state_seq: 0,
            fire_seq: 0,
            chat_preset_cursor: 0,
            pending_host_join: false,
            ev_buf: Vec::with_capacity(32),
            lobby_ev_buf: Vec::with_capacity(8),
        }
    }

    #[inline(never)]
    pub fn configure(&mut self, server_url: &str, player_name: Option<&str>, mp_no_bots: bool) {
        if !server_url.trim().is_empty() {
            self.server_url = server_url.trim().to_string();
            self.http_url = ws_to_http_url(&self.server_url);
        }
        self.callsign = default_callsign(player_name);
        self.lobby.callsign = self.callsign;
        self.mp_no_bots = mp_no_bots;
    }

    #[inline]
    pub fn is_online_match(&self) -> bool {
        self.active && self.joined
    }

    #[inline]
    pub fn ping_ms(&self) -> u16 {
        let p = self.net.ping_ms();
        if p > 0 { p } else { self.lobby.server_rtt_ms }
    }

    #[inline]
    pub fn human_player_count(&self) -> u8 {
        if !self.roster.is_empty() {
            self.roster.len().min(32) as u8
        } else if self.joined {
            (self.remotes.len() + 1).min(32) as u8
        } else {
            0
        }
    }

    #[inline(never)]
    pub fn cycle_faction_pref(&mut self) {
        self.faction_pref = match self.faction_pref {
            FACTION_AUTO => FACTION_VANGUARD,
            FACTION_VANGUARD => FACTION_DOMINION,
            _ => FACTION_AUTO,
        };
        self.lobby.faction_pref = self.faction_pref;
    }

    #[inline(never)]
    pub fn enter_lobby(&mut self) {
        self.lobby.callsign = self.callsign;
        self.lobby.faction_pref = self.faction_pref;
        self.lobby.code_focused = false;
        self.lobby.connecting = false;
        self.lobby.is_error = false;
        self.lobby.status_text = encode_ascii_fixed("QUERYING GOOGLE CLOUD RUN...");
        self.pending_host_join = false;
        self.refresh_lobby();
    }

    #[inline(never)]
    pub fn refresh_lobby(&mut self) {
        self.lobby.server_checking = true;
        self.lobby_refresh_accum = 0.0;
        self.net.fetch_health(&self.http_url);
        self.net.fetch_rooms(&self.http_url);
    }

    #[inline(never)]
    pub fn host_room(&mut self, params: RoomCreateParams) {
        self.pending_host_join = true;
        self.lobby.connecting = true;
        self.lobby.is_error = false;
        self.lobby.status_text = encode_ascii_fixed("CREATING CLOUD RUN ROOM...");
        self.net.create_room(&self.http_url, params);
    }

    #[inline(never)]
    pub fn connect_room(&mut self, room_code: &str, class_id: u8) {
        let clean_code = encode_ascii_fixed::<ROOM_CODE_LEN>(room_code);
        let code_str = decode_ascii_str(&clean_code);
        let target = if code_str.is_empty() {
            "QUICK"
        } else {
            &code_str
        };
        let ws_url = build_ws_room_url(&self.server_url, target);
        let join_msg = ClientMsg::Join {
            callsign: self.callsign,
            room_code: encode_ascii_fixed(target),
            faction_pref: self.faction_pref,
            class_id,
        };

        self.remotes.clear();
        self.roster.clear();
        self.room_config = MpRoomConfig::default();
        self.notice_text = [0; 48];
        self.notice_is_error = false;
        self.notice_timer = 0.0;
        self.pending_welcome = None;
        self.pending_match_reset = None;
        self.pending_side_change = None;
        self.pending_host_join = false;
        self.active = true;
        self.joined = false;
        self.local_player_id = 0;
        self.room_code = encode_ascii_fixed(target);
        self.state_send_accum = 0.0;
        self.cp_send_accum = 0.0;
        self.lobby.connecting = true;
        self.lobby.is_error = false;
        self.lobby.status_text = encode_ascii_fixed("CONNECTING TO CLOUD RUN...");
        self.net.connect(&ws_url, join_msg);
    }

    #[inline(never)]
    pub fn disconnect(&mut self) {
        self.net.disconnect();
        self.active = false;
        self.joined = false;
        self.local_player_id = 0;
        self.room_code = [0; ROOM_CODE_LEN];
        self.remotes.clear();
        self.roster.clear();
        self.room_config = MpRoomConfig::default();
        self.notice_text = [0; 48];
        self.notice_is_error = false;
        self.notice_timer = 0.0;
        self.pending_welcome = None;
        self.pending_match_reset = None;
        self.pending_side_change = None;
        self.pending_host_join = false;
        self.lobby.connecting = false;
    }

    #[inline(never)]
    pub fn set_notice(&mut self, text: &str, is_error: bool) {
        self.notice_text = encode_ascii_fixed(text);
        self.notice_is_error = is_error;
        self.notice_timer = 4.5;
    }

    #[inline(never)]
    pub fn set_notice_raw(&mut self, raw: [u8; 48], is_error: bool) {
        self.notice_text = raw;
        self.notice_is_error = is_error;
        self.notice_timer = 4.5;
    }

    #[inline(never)]
    pub fn send_room_config_req(
        &mut self,
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
    ) {
        if !self.is_online_match() {
            return;
        }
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
        if self.room_config.map_locked {
            self.set_notice("MAP LOCKED // PLAYERS SPAWNED", true);
        } else {
            // Optimistic local preview so rapid clicks cycle smoothly even over WAN RTT
            self.room_config.seed = s;
            self.room_config.biome = b;
            self.room_config.archetype = a;
            self.room_config.density = d;
            self.room_config.map_size = ms;
            self.room_config.weather = w;
        }
        let _ = self.net.send(&ClientMsg::RoomConfigReq {
            seed: s,
            biome: b,
            archetype: a,
            density: d,
            map_size: ms,
            weather: w,
        });
    }

    #[inline(never)]
    pub fn request_switch_side(&mut self, target_faction: Faction) {
        if !self.is_online_match() {
            return;
        }
        let wire = if target_faction == Faction::Dominion {
            FACTION_DOMINION
        } else {
            FACTION_VANGUARD
        };
        let _ = self.net.send(&ClientMsg::SwitchSideReq {
            target_faction: wire,
        });
    }

    #[inline(never)]
    pub fn toggle_intermission_ready(&mut self) {
        if !self.is_online_match() {
            return;
        }
        self.room_config.local_ready = !self.room_config.local_ready;
        let _ = self.net.send(&ClientMsg::IntermissionReady {
            ready: self.room_config.local_ready,
        });
    }

    #[inline(never)]
    pub fn push_code_char(&mut self, b: u8) {
        let upper = if b.is_ascii_lowercase() { b - 32 } else { b };
        if !upper.is_ascii_alphanumeric() {
            return;
        }
        let idx = self.lobby.code_len as usize;
        if idx < ROOM_CODE_LEN {
            self.lobby.code_input[idx] = upper;
            self.lobby.code_len += 1;
        }
    }

    #[inline(never)]
    pub fn pop_code_char(&mut self) {
        if self.lobby.code_len > 0 {
            self.lobby.code_len -= 1;
            self.lobby.code_input[self.lobby.code_len as usize] = 0;
        }
    }

    pub fn code_input_str(&self) -> String {
        let n = (self.lobby.code_len as usize).min(ROOM_CODE_LEN);
        decode_ascii_str(&self.lobby.code_input[..n])
    }

    /// Polls async REST lobby responses and triggers periodic 5s room-browser refresh while in Lobby.
    #[inline(never)]
    pub fn poll_lobby(&mut self, dt: f32, class_id: u8, in_lobby_phase: bool) {
        if in_lobby_phase {
            self.lobby_refresh_accum += dt;
            if self.lobby_refresh_accum >= LOBBY_AUTO_REFRESH_SEC && !self.lobby.connecting {
                self.refresh_lobby();
            }
        }

        self.lobby_ev_buf.clear();
        self.net.poll_lobby_events(&mut self.lobby_ev_buf);
        let mut auto_join_code: Option<String> = None;
        for ev in self.lobby_ev_buf.drain(..) {
            match ev {
                LobbyEvent::Health(Ok(h)) => {
                    self.lobby.server_checking = false;
                    self.lobby.server_online = h.ok;
                    self.lobby.server_rtt_ms = h.rtt_ms;
                    self.lobby.server_rooms = h.rooms;
                    self.lobby.server_players = h.players;
                    if !self.lobby.connecting && !self.lobby.is_error {
                        self.lobby.status_text = encode_ascii_fixed("GOOGLE CLOUD RUN READY");
                    }
                }
                LobbyEvent::Health(Err(err)) => {
                    self.lobby.server_checking = false;
                    self.lobby.server_online = false;
                    self.lobby.is_error = true;
                    self.lobby.status_text = err;
                }
                LobbyEvent::Rooms(Ok(rooms)) => {
                    self.lobby.rooms.clear();
                    for r in rooms.into_iter().take(8) {
                        self.lobby.rooms.push(LobbyRoomRow {
                            code: r.code,
                            biome: r.biome,
                            density: r.density,
                            map_size: r.map_size,
                            players: r.players,
                            max_players: r.max_players,
                            vanguard_tickets: r.vanguard_tickets,
                            dominion_tickets: r.dominion_tickets,
                            phase: r.phase,
                        });
                    }
                }
                LobbyEvent::Rooms(Err(err)) => {
                    if !self.lobby.connecting {
                        self.lobby.is_error = true;
                        self.lobby.status_text = err;
                    }
                }
                LobbyEvent::RoomCreated(Ok(created)) => {
                    if self.pending_host_join {
                        self.pending_host_join = false;
                        auto_join_code = Some(decode_ascii_str(&created.code));
                    }
                }
                LobbyEvent::RoomCreated(Err(err)) => {
                    self.pending_host_join = false;
                    self.lobby.connecting = false;
                    self.lobby.is_error = true;
                    self.lobby.status_text = err;
                }
            }
        }
        if let Some(code) = auto_join_code {
            self.connect_room(&code, class_id);
        }
    }

    /// Drains all inbound WebSocket packets and synchronizes remote players, combat, CPs, and tickets.
    #[inline(never)]
    pub fn step_inbound(&mut self, dt: f32, hooks: &mut MpSimHooks<'_>) {
        if !self.active {
            return;
        }
        self.mp_time += dt;
        self.notice_timer = (self.notice_timer - dt).max(0.0);
        for r in &mut self.remotes {
            r.step_visual_timers(dt, self.mp_time);
        }

        self.ev_buf.clear();
        self.net.poll_events(&mut self.ev_buf);
        let mut events = core::mem::take(&mut self.ev_buf);
        for ev in events.drain(..) {
            match ev {
                NetEvent::Connected => {
                    self.lobby.status_text = encode_ascii_fixed("CONNECTED // JOINING ROOM...");
                }
                NetEvent::Disconnected(reason) => {
                    self.active = false;
                    self.joined = false;
                    self.remotes.clear();
                    self.roster.clear();
                    self.lobby.connecting = false;
                    self.lobby.is_error = true;
                    self.lobby.status_text = reason;
                    if !matches!(*hooks.game_phase, GamePhase::Title | GamePhase::Lobby) {
                        *hooks.game_phase = GamePhase::Lobby;
                        self.refresh_lobby();
                    }
                }
                NetEvent::Message(msg) => self.handle_server_msg(msg, hooks),
            }
        }
        self.ev_buf = events;
    }

    #[inline(never)]
    fn handle_server_msg(&mut self, msg: ServerMsg, hooks: &mut MpSimHooks<'_>) {
        match msg {
            ServerMsg::Welcome {
                player_id,
                room_code,
                seed,
                biome,
                archetype,
                density,
                map_size,
                weather,
                assigned_faction,
                tick_rate_hz,
                ..
            } => {
                self.joined = true;
                self.local_player_id = player_id;
                self.room_code = room_code;
                self.assigned_faction = assigned_faction;
                self.tick_rate_hz = tick_rate_hz.clamp(10, 60);
                self.lobby.connecting = false;
                self.lobby.is_error = false;
                self.lobby.status_text = encode_ascii_fixed("JOINED ROOM");
                self.remotes.clear();
                self.room_config = MpRoomConfig {
                    seed,
                    biome,
                    archetype,
                    density,
                    map_size,
                    weather,
                    map_locked: false,
                    intermission_secs: 0,
                    ready_count: 0,
                    total_players: 1,
                    local_ready: false,
                };
                self.pending_welcome = Some(WelcomeWorldSync {
                    seed: seed as u64,
                    biome,
                    archetype,
                    density,
                    map_size,
                    weather,
                    assigned_faction,
                });
            }
            ServerMsg::WorldSnapshot {
                vanguard_tickets,
                dominion_tickets,
                match_phase,
                cp_count,
                cps,
                players,
                ..
            } => {
                if !self.joined {
                    return;
                }
                *hooks.vanguard_tickets = vanguard_tickets as i32;
                *hooks.dominion_tickets = dominion_tickets as i32;

                let n_cp = (cp_count as usize).min(hooks.world.command_posts.len());
                for (dst, src) in hooks
                    .world
                    .command_posts
                    .iter_mut()
                    .zip(cps.iter())
                    .take(n_cp)
                {
                    let prev_owner = dst.owner;
                    dst.owner = wire_to_faction(src.owner);
                    dst.capture_progress = src.progress_f32();
                    dst.contested = src.contested != 0;
                    if dst.owner != prev_owner && dst.owner != Faction::Neutral {
                        AudioCue::push_ui(hooks.sounds, SoundEvent::CaptureComplete);
                        push_mp_feed(
                            hooks.kill_feed,
                            &[dst.owner.name(), " CAPTURED ", dst.spec.name],
                            dst.owner,
                        );
                    }
                }

                // Update roster & remote player interpolation buffers
                self.roster.clear();
                for snap in &players {
                    let is_local = snap.player_id == self.local_player_id;
                    self.roster.push(MpRosterRow {
                        callsign: snap.callsign,
                        faction: snap.faction,
                        kills: snap.kills,
                        deaths: snap.deaths,
                        ping_ms: if is_local {
                            self.ping_ms()
                        } else {
                            snap.ping_ms
                        },
                        is_local,
                    });
                    if is_local {
                        continue;
                    }
                    if let Some(existing) = self
                        .remotes
                        .iter_mut()
                        .find(|r| r.player_id == snap.player_id)
                    {
                        existing.push_snap(snap, self.mp_time);
                    } else if self.remotes.len() < 32 {
                        self.remotes
                            .push(RemotePlayerInterp::from_snap(snap, self.mp_time));
                    }
                }
                self.remotes
                    .retain(|r| players.iter().any(|s| s.player_id == r.player_id));

                // Sync authoritative match victory/defeat phase (including while paused!)
                if matches!(
                    *hooks.game_phase,
                    GamePhase::Playing | GamePhase::Respawn | GamePhase::Paused
                ) {
                    let local_fac = hooks.world.player().faction;
                    if match_phase == MATCH_PHASE_VANGUARD_WIN {
                        *hooks.game_phase = if local_fac == Faction::Vanguard {
                            AudioCue::push_ui(hooks.sounds, SoundEvent::Victory);
                            GamePhase::Victory
                        } else {
                            AudioCue::push_ui(hooks.sounds, SoundEvent::Defeat);
                            GamePhase::Defeat
                        };
                    } else if match_phase == MATCH_PHASE_DOMINION_WIN {
                        *hooks.game_phase = if local_fac == Faction::Dominion {
                            AudioCue::push_ui(hooks.sounds, SoundEvent::Victory);
                            GamePhase::Victory
                        } else {
                            AudioCue::push_ui(hooks.sounds, SoundEvent::Defeat);
                            GamePhase::Defeat
                        };
                    }
                }
            }
            ServerMsg::RemoteFire {
                shooter_id,
                origin,
                dir,
                weapon_kind,
                faction,
                speed,
                ..
            } => {
                if shooter_id == self.local_player_id {
                    return;
                }
                if let Some(r) = self.remotes.iter_mut().find(|r| r.player_id == shooter_id) {
                    r.muzzle_flash = 0.08;
                    r.last_weapon_kind = Some(weapon_kind);
                }
                let fac = wire_to_faction(faction);
                let orig = Vec3::from_array(origin);
                let d = Vec3::from_array(dir).normalize_or_zero();
                if d.length_squared() < 1e-4 {
                    return;
                }
                let spd = speed.clamp(40.0, 900.0);
                let color = if fac == Faction::Vanguard {
                    [0.26, 0.88, 1.0, 1.0]
                } else {
                    [1.0, 0.30, 0.20, 1.0]
                };
                let (kind, scale, sound_ev) = match weapon_kind {
                    1 => (
                        ProjectileKind::FighterLaser,
                        Vec3::new(0.42, 0.42, 7.5),
                        SoundEvent::HeavyFire,
                    ),
                    2 => (
                        ProjectileKind::TankShell,
                        Vec3::new(0.55, 0.55, 4.2),
                        SoundEvent::HeavyFire,
                    ),
                    3 => (
                        ProjectileKind::SniperBolt,
                        Vec3::new(0.18, 0.18, 4.8),
                        SoundEvent::SniperFire,
                    ),
                    _ => (
                        ProjectileKind::InfantryBlaster,
                        Vec3::new(0.20, 0.20, 2.6),
                        SoundEvent::BlasterFire,
                    ),
                };
                // Visual-only remote bolt (`damage: 0.0`): server HitConfirm owns authoritative damage!
                hooks.world.spawn_projectile(Projectile {
                    position: orig,
                    origin: orig,
                    velocity: d * spd,
                    faction: fac,
                    kind,
                    owner_is_player: false,
                    source: ProjectileSource::Inferred,
                    damage: 0.0,
                    splash_radius: 0.0,
                    ttl: 2.2,
                    max_ttl: 2.2,
                    scale,
                    color,
                    homing_target: None,
                });
                if let Some(cue) = spatialize_cue(
                    sound_ev,
                    orig,
                    hooks.listener_pos,
                    hooks.listener_right,
                    16.0,
                    180.0,
                ) {
                    hooks.sounds.push(cue);
                }
            }
            ServerMsg::HitConfirm {
                attacker_id,
                victim_id,
                new_hp,
                new_shield,
                killed,
                headshot,
            } => {
                if attacker_id == self.local_player_id {
                    let max_v = self
                        .remotes
                        .iter()
                        .find(|r| r.player_id == victim_id)
                        .map_or(140.0, |r| (r.max_hp as f32 + r.max_shield as f32).max(1.0));
                    let rem_frac = (new_hp as f32 + new_shield as f32) / max_v;
                    *hooks.hit_marker = (*hooks.hit_marker).max(if killed { 0.42 } else { 0.28 });
                    if killed {
                        *hooks.kill_marker = (*hooks.kill_marker).max(0.45);
                    }
                    let pitch = hit_confirm_pitch(rem_frac, killed, headshot);
                    let ev = if new_shield > 0 && !killed {
                        SoundEvent::ShieldHit
                    } else {
                        SoundEvent::HitConfirm
                    };
                    AudioCue::push_ui_pitched(hooks.sounds, ev, pitch);
                    let base_cue = if killed {
                        HapticCue::KillConfirm
                    } else {
                        HapticCue::HitConfirm
                    };
                    if headshot {
                        hooks
                            .pending_haptic
                            .push_dual(base_cue, HapticCue::HeadshotConfirm);
                    } else {
                        hooks.pending_haptic.push(base_cue);
                    }
                }
                if victim_id == self.local_player_id {
                    let p = hooks.world.player_mut();
                    let prev_shield = p.shield;
                    let prev_hp = p.health;
                    let nhp = (new_hp as f32).min(p.max_health);
                    let nshd = (new_shield as f32).min(p.max_shield);
                    p.health = nhp;
                    p.shield = nshd;
                    p.shield_regen_delay = 3.0;
                    *hooks.damage_flash =
                        (*hooks.damage_flash).max(if killed { 0.65 } else { 0.38 });
                    if prev_shield > 0.0 && nshd <= 0.0 {
                        AudioCue::push_ui(hooks.sounds, SoundEvent::ShieldHit);
                        hooks.pending_haptic.push(HapticCue::ShieldBreak);
                    } else if prev_hp - nhp >= 22.0 || killed {
                        hooks.pending_haptic.push(HapticCue::HeavyDamage);
                    } else if prev_hp > nhp || prev_shield > nshd {
                        hooks
                            .pending_haptic
                            .push_rumble_only(HapticCue::LightDamage);
                    }
                    if killed && hooks.world.player().alive {
                        hooks
                            .pending_haptic
                            .push_rumble_override(HapticCue::PlayerEliminated);
                    }
                    // Directional indicator toward attacker
                    if let Some(att) = self.remotes.iter().find(|r| r.player_id == attacker_id) {
                        let att_pos = att.sample_pose(self.mp_time).pos;
                        let delta = att_pos - hooks.world.player().position;
                        let xz = Vec2::new(delta.x, delta.z).normalize_or_zero();
                        if xz.length_squared() > 0.1 {
                            if hooks.damage_sources.len() >= 6 {
                                hooks.damage_sources.remove(0);
                            }
                            hooks.damage_sources.push(crate::sim::DamageSource {
                                world_dir_xz: xz,
                                remaining_sec: crate::sim::DAMAGE_INDICATOR_DURATION,
                            });
                        }
                    }
                    if killed && hooks.world.player().alive {
                        const DEATH_ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
                        *hooks.death_info = if let Some(att) =
                            self.remotes.iter().find(|r| r.player_id == attacker_id)
                        {
                            let cause = remote_killer_cause_parts(att, self.mp_time);
                            DeathAttribution::from_fixed_killer(
                                &att.callsign,
                                &cause,
                                att.faction,
                                headshot,
                                true,
                            )
                        } else {
                            DeathAttribution::new(
                                "ENEMY PLAYER",
                                "BLASTER FIRE",
                                hooks.world.player().faction.enemy(),
                                headshot,
                                true,
                            )
                        };
                        let (ship_id, tank_id) = {
                            let p = hooks.world.player_mut();
                            p.alive = false;
                            p.health = 0.0;
                            p.shield = 0.0;
                            p.respawn_timer = 3.5;
                            (p.in_ship_id.take(), p.in_tank_id.take())
                        };
                        if let Some(sid) = ship_id
                            && let Some(s) = hooks.world.fighter_by_id_mut(sid)
                        {
                            let exp_pos = s.position;
                            s.alive = false;
                            s.health = 0.0;
                            s.shield = 0.0;
                            s.pilot = if s.home_pad.is_some()
                                || s.home_cruiser.is_some()
                                || s.home_indoor_bay.is_some()
                            {
                                PilotKind::Parked
                            } else {
                                PilotKind::Ai
                            };
                            hooks
                                .world
                                .spawn_explosion(exp_pos, 18.0, DEATH_ORANGE, 0.95);
                            AudioCue::push_ui(hooks.sounds, SoundEvent::Explosion);
                        }
                        if let Some(tid) = tank_id
                            && let Some(t) = hooks.world.tank_by_id_mut(tid)
                        {
                            let exp_pos = t.position + Vec3::new(0.0, 1.4, 0.0);
                            t.alive = false;
                            t.health = 0.0;
                            t.shield = 0.0;
                            t.velocity = Vec3::ZERO;
                            t.boosting = false;
                            t.pilot = if t.home_cp.is_some() {
                                PilotKind::Parked
                            } else {
                                PilotKind::Ai
                            };
                            hooks
                                .world
                                .spawn_explosion(exp_pos, 14.0, DEATH_ORANGE, 0.90);
                            AudioCue::push_ui(hooks.sounds, SoundEvent::Explosion);
                        }
                        *hooks.game_phase = GamePhase::Respawn;
                    }
                }
            }
            ServerMsg::KillEvent {
                killer_id,
                killer_name,
                victim_id,
                victim_name,
                killer_faction,
                headshot,
                ..
            } => {
                let k_str = decode_ascii_str(&killer_name);
                let v_str = decode_ascii_str(&victim_name);
                let k_fac = wire_to_faction(killer_faction);
                if headshot {
                    push_mp_feed(hooks.kill_feed, &[&k_str, " [HS] ", &v_str], k_fac);
                } else {
                    push_mp_feed(hooks.kill_feed, &[&k_str, " -> ", &v_str], k_fac);
                }
                if victim_id == self.local_player_id {
                    if let Some(att) = self.remotes.iter().find(|r| r.player_id == killer_id) {
                        let cause = remote_killer_cause_parts(att, self.mp_time);
                        *hooks.death_info = DeathAttribution::from_fixed_killer(
                            &killer_name,
                            &cause,
                            k_fac,
                            headshot,
                            true,
                        );
                    } else if hooks.death_info.active && hooks.death_info.is_human_player {
                        let prev_cause = hooks.death_info.cause_label;
                        let prev_cause_len = hooks.death_info.cause_len;
                        let mut updated = DeathAttribution::from_fixed_killer(
                            &killer_name,
                            &["BLASTER FIRE"],
                            k_fac,
                            headshot,
                            true,
                        );
                        if prev_cause_len > 0 {
                            updated.cause_label = prev_cause;
                            updated.cause_len = prev_cause_len;
                        }
                        *hooks.death_info = updated;
                    } else {
                        *hooks.death_info = DeathAttribution::from_fixed_killer(
                            &killer_name,
                            &["BLASTER FIRE"],
                            k_fac,
                            headshot,
                            true,
                        );
                    }
                }
                if killer_id == self.local_player_id {
                    *hooks.player_kills = hooks.player_kills.saturating_add(1);
                    *hooks.kill_marker = (*hooks.kill_marker).max(0.45);
                    *hooks.player_score = hooks.player_score.saturating_add(150);
                    hooks.score_popups.push(ScorePopup {
                        text: if headshot {
                            "HEADSHOT ELIMINATION"
                        } else {
                            "PLAYER ELIMINATED"
                        },
                        points: 150,
                        age_sec: 0.0,
                        faction: k_fac,
                    });
                    while hooks.score_popups.len() > 5 {
                        hooks.score_popups.remove(0);
                    }
                    if headshot {
                        hooks
                            .pending_haptic
                            .push_dual(HapticCue::KillConfirm, HapticCue::HeadshotConfirm);
                    } else {
                        hooks.pending_haptic.push(HapticCue::KillConfirm);
                    }
                }
            }
            ServerMsg::PlayerJoined {
                callsign, faction, ..
            } => {
                let name = decode_ascii_str(&callsign);
                push_mp_feed(
                    hooks.kill_feed,
                    &[&name, " JOINED"],
                    wire_to_faction(faction),
                );
            }
            ServerMsg::PlayerLeft {
                player_id,
                callsign,
                faction,
            } => {
                self.remotes.retain(|r| r.player_id != player_id);
                let name = decode_ascii_str(&callsign);
                push_mp_feed(hooks.kill_feed, &[&name, " LEFT"], wire_to_faction(faction));
            }
            ServerMsg::TacticalPing {
                sender_name,
                faction,
                preset_id,
                ..
            } => {
                let name = decode_ascii_str(&sender_name);
                let preset = chat_preset_text(preset_id);
                push_mp_feed(
                    hooks.kill_feed,
                    &[&name, ": ", preset],
                    wire_to_faction(faction),
                );
                AudioCue::push_ui_pitched(hooks.sounds, SoundEvent::CaptureTick, 1.18);
            }
            ServerMsg::Pong { .. } => {}
            ServerMsg::RoomConfigState {
                seed,
                biome,
                archetype,
                density,
                map_size,
                weather,
                map_locked,
                intermission_secs,
                ready_count,
                total_players,
            } => {
                let keep_ready = self.room_config.local_ready && ready_count > 0;
                self.room_config = MpRoomConfig {
                    seed,
                    biome,
                    archetype,
                    density,
                    map_size,
                    weather,
                    map_locked,
                    intermission_secs,
                    ready_count,
                    total_players,
                    local_ready: keep_ready,
                };
            }
            ServerMsg::SideChanged {
                player_id,
                new_faction,
            } => {
                let fac = wire_to_faction(new_faction);
                if player_id == self.local_player_id {
                    self.assigned_faction = new_faction;
                    self.pending_side_change = Some(fac);
                    for row in &mut self.roster {
                        if row.is_local {
                            row.faction = new_faction;
                        }
                    }
                    self.set_notice(
                        if fac == Faction::Dominion {
                            "SWITCHED SIDE: DOMINION"
                        } else {
                            "SWITCHED SIDE: VANGUARD"
                        },
                        false,
                    );
                    let name = decode_ascii_str(&self.callsign);
                    push_mp_feed(hooks.kill_feed, &[&name, " -> ", fac.name()], fac);
                    AudioCue::push_ui_pitched(hooks.sounds, SoundEvent::CaptureTick, 1.18);
                    hooks.pending_haptic.push(HapticCue::UiSelect);
                } else {
                    let mut remote_name = [0u8; CALLSIGN_LEN];
                    if let Some(r) = self.remotes.iter_mut().find(|r| r.player_id == player_id) {
                        r.faction = fac;
                        remote_name = r.callsign;
                    }
                    if remote_name[0] != 0 {
                        for row in &mut self.roster {
                            if !row.is_local && row.callsign == remote_name {
                                row.faction = new_faction;
                            }
                        }
                        let name = decode_ascii_str(&remote_name);
                        push_mp_feed(hooks.kill_feed, &[&name, " -> ", fac.name()], fac);
                    }
                }
            }
            ServerMsg::MatchReset {
                new_seed,
                biome,
                archetype,
                density,
                map_size,
                weather,
                winner_faction,
            } => {
                self.room_config = MpRoomConfig {
                    seed: new_seed,
                    biome,
                    archetype,
                    density,
                    map_size,
                    weather,
                    map_locked: true,
                    intermission_secs: 0,
                    ready_count: 0,
                    total_players: self.human_player_count(),
                    local_ready: false,
                };
                push_mp_feed(hooks.kill_feed, &["NEXT ROUND STARTING"], Faction::Neutral);
                self.pending_match_reset = Some(MatchResetSync {
                    new_seed,
                    biome,
                    archetype,
                    density,
                    map_size,
                    weather,
                    winner_faction,
                });
            }
            ServerMsg::Error { message, .. } => {
                self.lobby.is_error = true;
                self.lobby.connecting = false;
                self.lobby.status_text = message;
                self.set_notice_raw(message, true);
                if !self.joined {
                    self.active = false;
                    self.net.disconnect();
                } else {
                    let text = decode_ascii_str(&message);
                    push_mp_feed(hooks.kill_feed, &["NET: ", &text], Faction::Dominion);
                }
            }
        }
    }

    /// Sends 20 Hz `PlayerState` and `CpAction` packets while connected and joined.
    #[inline(never)]
    pub fn step_outbound(&mut self, dt: f32, world: &World, game_phase: GamePhase) {
        if !self.is_online_match() {
            return;
        }
        let interval = 1.0 / (self.tick_rate_hz.max(10) as f32);
        self.state_send_accum += dt;
        self.cp_send_accum += dt;

        if self.state_send_accum >= interval {
            self.state_send_accum = 0.0;
            self.state_seq = self.state_seq.wrapping_add(1);
            let p = world.player();
            let (pos, vel, yaw, pitch, vehicle_kind, hp, shield, mut flags) = if let Some(sid) =
                p.in_ship_id
                && let Some(ship) = world.fighter_by_id(sid)
            {
                let mut fl = if p.alive && ship.alive {
                    STATE_ALIVE
                } else {
                    0
                };
                if ship.boosting {
                    fl |= STATE_SPRINTING;
                }
                if ship.muzzle_flash_timer > 0.0 {
                    fl |= STATE_FIRING;
                }
                (
                    ship.position,
                    ship.velocity,
                    ship.yaw,
                    ship.pitch,
                    VEHICLE_STARFIGHTER,
                    ship.health.ceil().clamp(0.0, 65535.0) as u16,
                    ship.shield.ceil().clamp(0.0, 65535.0) as u16,
                    fl,
                )
            } else if let Some(tid) = p.in_tank_id
                && let Some(tank) = world.tank_by_id(tid)
            {
                let mut fl = if p.alive && tank.alive {
                    STATE_ALIVE
                } else {
                    0
                };
                if tank.boosting {
                    fl |= STATE_SPRINTING;
                }
                if tank.muzzle_flash_timer > 0.0 {
                    fl |= STATE_FIRING;
                }
                (
                    tank.position,
                    tank.velocity,
                    tank.turret_yaw,
                    tank.turret_pitch,
                    VEHICLE_HOVER_TANK,
                    tank.health.ceil().clamp(0.0, 65535.0) as u16,
                    tank.shield.ceil().clamp(0.0, 65535.0) as u16,
                    fl,
                )
            } else {
                let mut fl = if p.alive { STATE_ALIVE } else { 0 };
                if p.jet_active {
                    fl |= STATE_JETPACK;
                }
                if p.is_cloaked() {
                    fl |= STATE_CLOAKED;
                }
                if p.riot_shield_hp > 0.0 && p.riot_shield_max_hp > 0.0 {
                    fl |= STATE_RIOT_SHIELD;
                }
                if p.muzzle_flash_timer > 0.0 {
                    fl |= STATE_FIRING;
                }
                if p.sprinting {
                    fl |= STATE_SPRINTING;
                }
                if p.dodge_timer > 0.0 {
                    fl |= STATE_CROUCH_OR_DASH;
                }
                (
                    p.position,
                    p.velocity,
                    p.yaw,
                    p.pitch,
                    VEHICLE_FOOT,
                    p.health.ceil().clamp(0.0, 65535.0) as u16,
                    p.shield.ceil().clamp(0.0, 65535.0) as u16,
                    fl,
                )
            };
            if game_phase != GamePhase::Playing {
                flags &= !STATE_FIRING;
            }
            let anim_phase = ((p.walk_phase.rem_euclid(TAU) / TAU) * 255.0) as u8;
            let _ = self.net.send(&ClientMsg::PlayerState {
                seq: self.state_seq,
                pos: pos.to_array(),
                vel: vel.to_array(),
                yaw,
                pitch,
                state_flags: flags,
                class_id: class_to_wire(p.class),
                hp,
                shield,
                vehicle_kind,
                anim_phase,
            });
        }

        // Send CpAction while local player is alive inside a CP capture zone (foot or tank)
        if game_phase == GamePhase::Playing && self.cp_send_accum >= interval {
            let step_dt = self.cp_send_accum;
            self.cp_send_accum = 0.0;
            let p = world.player();
            if p.alive && p.in_ship_id.is_none() {
                let gpos = p
                    .in_tank_id
                    .and_then(|tid| world.tank_by_id(tid))
                    .map_or(p.position, |t| t.position);
                for (ci, cp) in world.command_posts.iter().enumerate() {
                    let dx = gpos.x - cp.position.x;
                    let dz = gpos.z - cp.position.z;
                    let dy = (gpos.y - cp.position.y).abs();
                    if dx * dx + dz * dz <= 28.0 * 28.0 && dy < 14.0 {
                        let _ = self.net.send(&ClientMsg::CpAction {
                            cp_index: ci as u8,
                            faction: faction_to_wire(p.faction),
                            delta: (0.14 * step_dt).clamp(0.005, 0.30),
                        });
                        break;
                    }
                }
            }
        }
    }

    /// Emits `FireEvent` for newly spawned local player projectiles.
    #[inline(never)]
    pub fn emit_local_fire_events(&mut self, newly_spawned: &[Projectile]) {
        if !self.is_online_match() || newly_spawned.is_empty() {
            return;
        }
        // Cap per-tick burst fire broadcasts (e.g. multi-pellet shotgun) to 2 packets
        let mut sent = 0usize;
        for proj in newly_spawned {
            if !proj.owner_is_player || proj.damage <= 0.0 {
                continue;
            }
            self.fire_seq = self.fire_seq.wrapping_add(1);
            let speed = proj.velocity.length();
            let dir = if speed > 1e-3 {
                proj.velocity / speed
            } else {
                Vec3::NEG_Z
            };
            let weapon_kind = match proj.kind {
                ProjectileKind::FighterLaser
                | ProjectileKind::Missile
                | ProjectileKind::ProtonTorpedo => 1,
                ProjectileKind::TankShell => 2,
                ProjectileKind::SniperBolt => 3,
                _ => 0,
            };
            let _ = self.net.send(&ClientMsg::FireEvent {
                seq: self.fire_seq,
                origin: proj.position.to_array(),
                dir: dir.to_array(),
                weapon_kind,
                faction: faction_to_wire(proj.faction),
                speed,
                damage: proj.damage,
            });
            sent += 1;
            if sent >= 2 {
                break;
            }
        }
    }

    #[inline(never)]
    pub fn send_respawn_req(&mut self, cp_index: usize, class: InfantryClass, faction: Faction) {
        if !self.is_online_match() {
            return;
        }
        let _ = self.net.send(&ClientMsg::RespawnReq {
            cp_index: cp_index.min(255) as u8,
            class_id: class_to_wire(class),
            faction: faction_to_wire(faction),
        });
    }

    #[inline(never)]
    pub fn send_next_chat_ping(&mut self) -> &'static str {
        let preset_id = self.chat_preset_cursor % 5;
        self.chat_preset_cursor = (self.chat_preset_cursor + 1) % 5;
        if self.is_online_match() {
            let _ = self.net.send(&ClientMsg::ChatPing { preset_id });
        }
        chat_preset_text(preset_id)
    }

    /// Tests local player projectiles against remote hostile human players (foot + headshot,
    /// starfighter, and hover tank hitboxes) and emits authoritative `ClientMsg::DamageClaim`s.
    #[inline(never)]
    pub fn check_local_projectiles_against_remotes(&mut self, dt: f32, world: &mut World) {
        if !self.is_online_match() || self.remotes.is_empty() {
            return;
        }
        let local_fac = world.player().faction;
        let now_sec = self.mp_time;

        let mut i = 0usize;
        while i < world.projectiles.len() {
            let proj = &world.projectiles[i];
            if !proj.owner_is_player || proj.damage <= 0.0 {
                i += 1;
                continue;
            }
            let p0 = proj.position;
            let p1 = p0 + proj.velocity * dt;
            let mut hit_claim: Option<(u16, u16, bool, u8, Vec3)> = None;

            for r in &mut self.remotes {
                if !r.alive || r.faction == local_fac || r.faction == Faction::Neutral {
                    continue;
                }
                let pose = r.sample_pose(now_sec);
                let (hit, headshot, hit_pos) = match pose.vehicle_kind {
                    VEHICLE_STARFIGHTER => (seg_sphere_hit(p0, p1, pose.pos, 5.2), false, pose.pos),
                    VEHICLE_HOVER_TANK => (
                        seg_sphere_hit(p0, p1, pose.pos + Vec3::new(0.0, 1.6, 0.0), 3.8),
                        false,
                        pose.pos + Vec3::new(0.0, 1.6, 0.0),
                    ),
                    _ => {
                        let head_c = pose.pos + Vec3::new(0.0, 1.58, 0.0);
                        let body_c = pose.pos + Vec3::new(0.0, 0.92, 0.0);
                        if seg_sphere_hit(p0, p1, head_c, 0.44) {
                            (true, true, head_c)
                        } else if seg_sphere_hit(p0, p1, body_c, 0.78) {
                            (true, false, body_c)
                        } else {
                            (false, false, Vec3::ZERO)
                        }
                    }
                };
                if hit {
                    let base = proj.effective_damage(hit_pos);
                    let raw_dmg = if headshot { base * 1.5 } else { base };
                    let dmg_u16 = raw_dmg.round().clamp(1.0, 120.0) as u16;
                    let wkind = match proj.kind {
                        ProjectileKind::FighterLaser | ProjectileKind::Missile => 1,
                        ProjectileKind::TankShell => 2,
                        ProjectileKind::SniperBolt => 3,
                        _ => 0,
                    };
                    r.hit_flash = 0.22;
                    hit_claim = Some((r.player_id, dmg_u16, headshot, wkind, hit_pos));
                    break;
                }
            }

            if let Some((target_player_id, damage, headshot, weapon_kind, impact)) = hit_claim {
                let col = world.projectiles[i].color;
                let splash = world.projectiles[i].splash_radius;
                world.spawn_explosion(impact, splash.max(1.8), col, 0.28);
                world.projectiles.swap_remove(i);
                let _ = self.net.send(&ClientMsg::DamageClaim {
                    target_player_id,
                    damage,
                    headshot,
                    weapon_kind,
                });
            } else {
                i += 1;
            }
        }
    }

    /// Emits full instanced 3D visuals for all alive remote human players via existing meshes.
    #[inline(never)]
    pub fn emit_remote_instances(
        &self,
        sim_time: f32,
        cam_eye: &Vec3,
        opaque: &mut Vec<RenderInstance>,
        additive: &mut Vec<RenderInstance>,
        lights: &mut Vec<PointLight>,
        light_scores: &mut [f32; 32],
    ) {
        if !self.is_online_match() || self.remotes.is_empty() {
            return;
        }
        const MAT_SHIP: [f32; 4] = [0.68, 0.24, 0.0, 12.0];
        for r in &self.remotes {
            if !r.alive {
                continue;
            }
            let pose = r.sample_pose(self.mp_time);
            match pose.vehicle_kind {
                VEHICLE_STARFIGHTER => {
                    let mesh = if r.faction == Faction::Dominion {
                        MeshId::DominionFighter
                    } else {
                        MeshId::VanguardFighter
                    };
                    let rot = Quat::from_euler_yxz(pose.yaw, pose.pitch, 0.0);
                    let col = if r.faction == Faction::Dominion {
                        [0.66, 0.54, 0.56, 1.0]
                    } else {
                        [0.84, 0.92, 1.0, 1.0]
                    };
                    let model = Mat4::from_scale_rotation_translation(Vec3::ONE, rot, pose.pos);
                    opaque.push(RenderInstance::new(
                        mesh,
                        model,
                        col,
                        MAT_SHIP,
                        pose.pos.y < 850.0,
                    ));
                    // Glowing faction engine trails
                    let fwd = rot.forward();
                    let right = rot.right();
                    let glow = if r.faction == Faction::Dominion {
                        [1.0, 0.34, 0.16, 0.88]
                    } else {
                        [0.24, 0.84, 1.0, 0.88]
                    };
                    let emat = [0.0, 1.0, 3.6, 3.0];
                    for &side in &[-1.42f32, 1.42] {
                        let epos = pose.pos - fwd * 8.2 + right * side;
                        let em = Mat4::from_scale_rotation_translation(
                            Vec3::new(0.42, 0.42, 1.55),
                            rot,
                            epos,
                        );
                        additive.push(RenderInstance::new(
                            MeshId::BlasterBolt,
                            em,
                            glow,
                            emat,
                            false,
                        ));
                    }
                }
                VEHICLE_HOVER_TANK => {
                    let mut tank = HoverTank::new_parked(
                        90_000 + r.player_id as u32,
                        r.faction,
                        pose.pos,
                        pose.yaw,
                        None,
                    );
                    tank.pilot = PilotKind::Ai;
                    tank.velocity = pose.vel;
                    tank.turret_yaw = pose.yaw;
                    tank.turret_pitch = pose.pitch;
                    tank.boosting = (pose.state_flags & STATE_SPRINTING) != 0;
                    tank.muzzle_flash_timer = r.muzzle_flash;
                    tank.hit_flash = r.hit_flash;
                    super::emit_hover_tank_instances(
                        &tank,
                        sim_time,
                        cam_eye,
                        opaque,
                        additive,
                        lights,
                        light_scores,
                    );
                }
                _ => {
                    let mut t = Trooper::new(
                        90_000 + r.player_id as u32,
                        false,
                        r.faction,
                        r.class,
                        pose.pos,
                    );
                    t.velocity = pose.vel;
                    t.yaw = pose.yaw;
                    t.legs_yaw = r.legs_yaw;
                    t.pitch = pose.pitch;
                    t.walk_phase = r.walk_phase;
                    t.grounded = (pose.state_flags & STATE_JETPACK) == 0 && pose.vel.y.abs() < 2.0;
                    t.sprinting = (pose.state_flags & STATE_SPRINTING) != 0;
                    t.jet_active = (pose.state_flags & STATE_JETPACK) != 0;
                    t.cloak_timer = if (pose.state_flags & STATE_CLOAKED) != 0 {
                        3.0
                    } else {
                        0.0
                    };
                    if (pose.state_flags & STATE_RIOT_SHIELD) != 0 {
                        t.riot_shield_max_hp = 180.0;
                        t.riot_shield_hp = 180.0;
                    }
                    if (pose.state_flags & STATE_CROUCH_OR_DASH) != 0 {
                        t.dodge_timer = 0.22;
                    }
                    t.muzzle_flash_timer = r.muzzle_flash;
                    t.hit_flash = r.hit_flash;
                    super::emit_trooper_instances(&t, sim_time, opaque, additive);
                }
            }
        }
    }

    /// Populates `HudState` with online badge metrics, floating callsign nametags,
    /// human scoreboard roster, and remote player radar/tactical-map dots.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub fn populate_hud(
        &self,
        hud: &mut HudState,
        view_proj: &Mat4,
        cam_eye: Vec3,
        cam_fwd: Vec3,
        ref_pos: Vec3,
        fwd_xz: Vec3,
        right_xz: Vec3,
        local_faction: Faction,
    ) {
        if hud.game_phase == GamePhase::Lobby {
            hud.lobby = self.lobby.clone();
        }
        hud.mp_online = self.is_online_match();
        hud.mp_room_code = self.room_code;
        hud.mp_player_count = self.human_player_count();
        hud.mp_ping_ms = self.ping_ms();
        hud.mp_room_config = self.room_config;
        hud.mp_notice_text = self.notice_text;
        hud.mp_notice_is_error = self.notice_is_error;
        hud.mp_notice_active = self.notice_timer > 0.0 && self.notice_text[0] != 0;
        hud.mp_nametags.clear();
        hud.mp_roster.clear();

        if !self.is_online_match() {
            return;
        }
        hud.mp_roster.extend_from_slice(&self.roster);

        let max_sq = (hud.radar_range * 1.15).powi(2);
        for r in &self.remotes {
            if !r.alive {
                continue;
            }
            let pose = r.sample_pose(self.mp_time);
            let is_enemy = r.faction != local_faction && r.faction != Faction::Neutral;
            let dist = pose.pos.distance(cam_eye);
            // Enemy optical camo hides nametag & radar blip beyond 8 m
            if is_enemy && (pose.state_flags & STATE_CLOAKED) != 0 && dist > 8.0 {
                continue;
            }

            // Radar blip
            let d = pose.pos - ref_pos;
            if d.x * d.x + d.z * d.z <= max_sq {
                let kind = match pose.vehicle_kind {
                    VEHICLE_STARFIGHTER => RadarBlipKind::Starfighter,
                    VEHICLE_HOVER_TANK => RadarBlipKind::HoverTank,
                    _ => RadarBlipKind::Infantry,
                };
                hud.radar_blips.push(RadarBlip {
                    rel_x: d.x * right_xz.x + d.z * right_xz.z,
                    rel_z: -(d.x * fwd_xz.x + d.z * fwd_xz.z),
                    rel_y: d.y,
                    faction: r.faction,
                    kind,
                });
            }

            // Tactical / Respawn map dot
            if hud.respawn_dots.len() < 96 {
                let kind = match pose.vehicle_kind {
                    VEHICLE_STARFIGHTER => RadarBlipKind::Starfighter,
                    VEHICLE_HOVER_TANK => RadarBlipKind::HoverTank,
                    _ => RadarBlipKind::Infantry,
                };
                hud.respawn_dots.push(RespawnMapDot {
                    map_pos: super::Simulation::project_world_to_map(
                        pose.pos.x,
                        pose.pos.z,
                        hud.map_extent,
                    ),
                    faction: r.faction,
                    kind,
                });
            }

            // Floating callsign nametag projection
            let max_tag_dist = if pose.vehicle_kind == VEHICLE_FOOT {
                180.0
            } else {
                650.0
            };
            if dist <= max_tag_dist && hud.mp_nametags.len() < 16 {
                let y_off = match pose.vehicle_kind {
                    VEHICLE_STARFIGHTER => 4.2,
                    VEHICLE_HOVER_TANK => 4.0,
                    _ => 2.25,
                };
                let head = pose.pos + Vec3::new(0.0, y_off, 0.0);
                if (head - cam_eye).dot(cam_fwd) > 0.5
                    && let Some(sp) = world_to_screen(view_proj, head, 1.0, 1.0)
                    && sp.x >= 0.02
                    && sp.x <= 0.98
                    && sp.y >= 0.06
                    && sp.y <= 0.92
                {
                    hud.mp_nametags.push(RemoteNametag {
                        screen_pos: Vec2::new(sp.x, sp.y),
                        callsign: r.callsign,
                        faction: r.faction,
                        health_frac: r.health_frac(),
                        distance_m: dist,
                        is_vehicle: pose.vehicle_kind != VEHICLE_FOOT,
                    });
                }
            }
        }
    }
}

#[inline]
fn seg_sphere_hit(a: Vec3, b: Vec3, center: Vec3, radius: f32) -> bool {
    let ab = b - a;
    let ab_len2 = ab.length_squared();
    let t = if ab_len2 > 1e-6 {
        clamp((center - a).dot(ab) / ab_len2, 0.0, 1.0)
    } else {
        0.0
    };
    let closest = a + ab * t;
    closest.distance_squared(center) <= radius * radius
}

#[inline(never)]
fn push_mp_feed(feed: &mut Vec<KillFeedEntry>, parts: &[&str], faction: Faction) {
    let len: usize = parts.iter().map(|s| s.len()).sum();
    let mut text = String::with_capacity(len);
    for &p in parts {
        text.push_str(p);
    }
    feed.push(KillFeedEntry {
        text,
        faction,
        age_sec: 0.0,
    });
    while feed.len() > 4 {
        feed.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_snap(id: u16, pos: [f32; 3], vel: [f32; 3], yaw: f32) -> RemotePlayerSnap {
        RemotePlayerSnap {
            player_id: id,
            callsign: encode_ascii_fixed("WINGMAN"),
            faction: FACTION_DOMINION,
            class_id: 0,
            pos,
            vel,
            yaw,
            pitch: 0.0,
            state_flags: STATE_ALIVE,
            hp: 100,
            max_hp: 100,
            shield: 30,
            max_shield: 30,
            vehicle_kind: VEHICLE_FOOT,
            anim_phase: 0,
            kills: 0,
            deaths: 0,
            score: 0,
            ping_ms: 42,
        }
    }

    #[test]
    fn snapshot_interpolation_and_bounded_extrapolation_are_smooth() {
        let mut r = RemotePlayerInterp::from_snap(
            &make_snap(7, [0.0, 10.0, 0.0], [10.0, 0.0, 0.0], 3.0),
            1.00,
        );
        // Second snapshot 50ms later wrapping yaw across +-PI (+3.0 -> -3.0 = +0.283 rad!)
        r.push_snap(
            &make_snap(7, [10.0, 10.0, 0.0], [10.0, 0.0, 0.0], -3.0),
            1.10,
        );

        // At now = 1.13s, render_t = 1.13 - 0.08 = 1.05s (exact midpoint between 1.00 and 1.10!)
        let mid = r.sample_pose(1.13);
        assert!((mid.pos.x - 5.0).abs() < 1e-3, "mid x={}", mid.pos.x);
        // Shortest-arc midpoint between +3.0 and -3.0 must pass near +-PI, NOT near 0!
        assert!(
            mid.yaw.abs() > 3.05,
            "shortest-angle yaw must wrap across PI, got {}",
            mid.yaw
        );

        // Late packet: now = 1.24s -> render_t = 1.16s (60ms past 1.10s) -> extrapolates +0.6m
        let ext1 = r.sample_pose(1.24);
        assert!((ext1.pos.x - 10.6).abs() < 1e-2, "ext1 x={}", ext1.pos.x);

        // Severe stall: now = 2.00s -> render_t = 1.92s -> clamped to MAX_EXTRAP_SEC (120ms = +1.2m)
        let ext_clamped = r.sample_pose(2.00);
        assert!(
            (ext_clamped.pos.x - 11.2).abs() < 1e-2,
            "extrapolation must clamp at 120ms, got x={}",
            ext_clamped.pos.x
        );
    }

    #[test]
    fn remote_hit_detection_emits_headshot_body_and_vehicle_hits_and_visual_instances() {
        let mut world = World::new(42);
        let mut mp = MultiplayerSession::new("ws://127.0.0.1:8080", Some("TESTER"), false);
        mp.active = true;
        mp.joined = true;
        mp.local_player_id = 1;
        mp.mp_time = 1.0;

        // Spawn 3 remote enemies: Foot, Starfighter, HoverTank
        let mut foot = make_snap(2, [20.0, 10.0, 0.0], [0.0; 3], 0.0);
        foot.state_flags = STATE_ALIVE | STATE_JETPACK | STATE_RIOT_SHIELD;
        foot.class_id = 4; // Jet
        let mut fighter = make_snap(3, [80.0, 60.0, 0.0], [0.0, 0.0, -40.0], 0.0);
        fighter.vehicle_kind = VEHICLE_STARFIGHTER;
        let mut tank = make_snap(4, [-30.0, 10.0, 0.0], [0.0; 3], 1.2);
        tank.vehicle_kind = VEHICLE_HOVER_TANK;

        mp.remotes.push(RemotePlayerInterp::from_snap(&foot, 0.90));
        mp.remotes
            .push(RemotePlayerInterp::from_snap(&fighter, 0.90));
        mp.remotes.push(RemotePlayerInterp::from_snap(&tank, 0.90));

        // Verify all 3 render cleanly via existing instanced meshes
        let mut opaque = Vec::new();
        let mut additive = Vec::new();
        let mut lights = Vec::new();
        let mut scores = [0.0f32; 32];
        mp.emit_remote_instances(
            1.0,
            &Vec3::ZERO,
            &mut opaque,
            &mut additive,
            &mut lights,
            &mut scores,
        );
        assert!(opaque.iter().any(|i| i.mesh == MeshId::TrooperBody));
        assert!(opaque.iter().any(|i| i.mesh == MeshId::DominionFighter));
        assert!(opaque.iter().any(|i| i.mesh == MeshId::HoverTank));
        assert!(
            additive.iter().any(|i| i.mesh == MeshId::Cone),
            "jetpack plume expected"
        );

        // Fire local player bolt straight into remote foot trooper's head -> bolt consumed & explosion spawned
        world.spawn_projectile(Projectile {
            position: Vec3::new(20.0, 11.58, 2.0),
            origin: Vec3::new(20.0, 11.58, 2.0),
            velocity: Vec3::new(0.0, 0.0, -180.0),
            faction: Faction::Vanguard,
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: true,
            source: ProjectileSource::SelfPlayer,
            damage: 30.0,
            splash_radius: 0.0,
            ttl: 2.0,
            max_ttl: 2.0,
            scale: Vec3::ONE,
            color: [0.2, 0.8, 1.0, 1.0],
            homing_target: None,
        });
        let exp_before = world.explosions.len();
        mp.check_local_projectiles_against_remotes(1.0 / 60.0, &mut world);
        assert!(
            world.projectiles.is_empty(),
            "bolt must be consumed on remote hit"
        );
        assert!(
            world.explosions.len() > exp_before,
            "remote impact spark expected"
        );
        assert!(mp.remotes[0].hit_flash > 0.0);
    }

    #[test]
    fn simulation_lobby_text_input_combat_sync_cloaked_nametag_and_leave_flow() {
        use crate::net::protocol::{CpSnap, MATCH_PHASE_PLAYING, MAX_CPS};
        use crate::sim::Simulation;
        use crate::types::{InputState, Key, TelemetrySnapshot};

        let mut sim = Simulation::new(42);
        assert_eq!(sim.game_phase, GamePhase::Title);

        // Press [P] on Title -> opens Online Multiplayer Lobby
        let mut inp = InputState::default();
        inp.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.game_phase, GamePhase::Lobby);

        // Focus room-code input [3], type "xk42", backspace once, type "9" -> "XK49"
        let mut inp = InputState::default();
        inp.set_key(Key::Num3, true);
        sim.step(1.0 / 60.0, &inp);
        assert!(sim.mp.lobby.code_focused);

        let mut inp = InputState::default();
        for &b in b"xk42" {
            inp.push_typed_ascii(b);
        }
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.mp.code_input_str(), "XK42");

        let mut inp = InputState {
            backspace_pressed: true,
            ..InputState::default()
        };
        inp.push_typed_ascii(b'9');
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.mp.code_input_str(), "XK49");

        // Unfocus & cycle [F] faction pref AUTO -> VANGUARD -> DOMINION -> AUTO
        let mut esc = InputState::default();
        esc.set_key(Key::Escape, true);
        sim.step(1.0 / 60.0, &esc);
        assert!(!sim.mp.lobby.code_focused);
        let mut fkey = InputState::default();
        fkey.set_key(Key::F, true);
        sim.step(1.0 / 60.0, &fkey);
        assert_eq!(sim.mp.faction_pref, FACTION_VANGUARD);

        // Simulate receiving Welcome + WorldSnapshot + RemoteFire + HitConfirm + KillEvent
        sim.mp.active = true;
        sim.mp.mp_no_bots = true;
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::Welcome {
                    player_id: 1,
                    room_code: encode_ascii_fixed("XK49"),
                    seed: 777,
                    biome: 1,
                    archetype: 0,
                    density: 1,
                    map_size: 0,
                    weather: 0,
                    assigned_faction: FACTION_VANGUARD,
                    tick_rate_hz: 20,
                    server_time_ms: 100,
                },
                &mut hooks,
            );
        }
        assert!(sim.mp.pending_welcome.is_some());
        let rev_before = sim.map_generation_rev;
        let idle = InputState::default();
        sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(
            sim.map_generation_rev > rev_before,
            "Welcome must trigger GPU map hot-swap"
        );
        assert_eq!(
            sim.world.troopers.len(),
            1,
            "--mp-no-bots must suppress local AI bots"
        );

        // Place visible enemy remote 18m ahead AND cloaked enemy remote 20m ahead -> only visible gets nametag!
        let p_pos = sim.world.player().position;
        let p_fwd = sim.world.player().forward_horizontal();
        let vis_pos = p_pos + p_fwd * 18.0;
        let cloak_pos = p_pos + p_fwd * 22.0 + sim.world.player().right_horizontal() * 4.0;
        let mut vis_snap = make_snap(2, vis_pos.to_array(), [0.0; 3], 0.0);
        vis_snap.callsign = encode_ascii_fixed("VISIBLE_FOE");
        let mut cloak_snap = make_snap(3, cloak_pos.to_array(), [0.0; 3], 0.0);
        cloak_snap.callsign = encode_ascii_fixed("GHOST_FOE");
        cloak_snap.state_flags = STATE_ALIVE | STATE_CLOAKED;

        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: p_pos,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            let mut cps = [CpSnap::default(); MAX_CPS];
            cps[0] = CpSnap {
                owner: FACTION_VANGUARD,
                progress: 200,
                contested: 0,
            };
            sim.mp.handle_server_msg(
                ServerMsg::WorldSnapshot {
                    tick: 5,
                    vanguard_tickets: 144,
                    dominion_tickets: 132,
                    match_phase: MATCH_PHASE_PLAYING,
                    cp_count: 4,
                    cps,
                    players: vec![vis_snap, cloak_snap],
                },
                &mut hooks,
            );
            sim.mp.handle_server_msg(
                ServerMsg::KillEvent {
                    killer_id: 1,
                    killer_name: encode_ascii_fixed("LOCAL_ACE"),
                    victim_id: 2,
                    victim_name: encode_ascii_fixed("VISIBLE_FOE"),
                    killer_faction: FACTION_VANGUARD,
                    victim_faction: FACTION_DOMINION,
                    headshot: false,
                },
                &mut hooks,
            );
        }
        assert_eq!(sim.vanguard_tickets, 144);
        assert_eq!(sim.dominion_tickets, 132);
        assert_eq!(sim.player_kills, 1);
        assert!(
            sim.kill_feed
                .iter()
                .any(|k| k.text == "LOCAL_ACE -> VISIBLE_FOE")
        );

        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap.hud.mp_online);
        assert!(
            snap.hud
                .mp_nametags
                .iter()
                .any(|t| decode_ascii_str(&t.callsign) == "VISIBLE_FOE"),
            "visible remote enemy must emit callsign nametag"
        );
        assert!(
            !snap
                .hud
                .mp_nametags
                .iter()
                .any(|t| decode_ascii_str(&t.callsign) == "GHOST_FOE"),
            "enemy with STATE_CLOAKED beyond 8m must hide nametag"
        );

        // Online Pause -> [L] Leave Match cleanly disconnects back to Title
        let mut pkey = InputState::default();
        pkey.set_key(Key::P, true);
        sim.step(1.0 / 60.0, &pkey);
        assert_eq!(sim.game_phase, GamePhase::Paused);

        // Online Pause still transitions to Victory/Defeat on server match_phase update
        // and online Victory ignores local [R] Rematch (waits for server MatchReset!)
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::WorldSnapshot {
                    tick: 9,
                    vanguard_tickets: 100,
                    dominion_tickets: 0,
                    match_phase: MATCH_PHASE_VANGUARD_WIN,
                    cp_count: 4,
                    cps: [CpSnap::default(); MAX_CPS],
                    players: Vec::new(),
                },
                &mut hooks,
            );
        }
        assert_eq!(sim.game_phase, GamePhase::Victory);
        let seed_before = sim.world.seed;
        let mut rkey = InputState::default();
        rkey.set_key(Key::R, true);
        sim.step(1.0 / 60.0, &rkey);
        assert_eq!(
            sim.game_phase,
            GamePhase::Victory,
            "online Victory must not locally reset_match on [R]"
        );
        assert_eq!(sim.world.seed, seed_before);

        // Killed while piloting a HoverTank cleanly releases/destroys the tank & enters Respawn
        sim.game_phase = GamePhase::Playing;
        if let Some(tank) = sim.world.hover_tanks.first_mut() {
            let tid = tank.id;
            tank.alive = true;
            tank.pilot = PilotKind::Player;
            sim.world.player_mut().alive = true;
            sim.world.player_mut().in_tank_id = Some(tid);
            let exp_before = sim.world.explosions.len();
            {
                let mut sounds = Vec::new();
                let mut haptic = PendingHaptics::default();
                let mut hooks = MpSimHooks {
                    world: &mut sim.world,
                    game_phase: &mut sim.game_phase,
                    vanguard_tickets: &mut sim.vanguard_tickets,
                    dominion_tickets: &mut sim.dominion_tickets,
                    player_kills: &mut sim.player_kills,
                    player_score: &mut sim.player_score,
                    hit_marker: &mut sim.hit_marker,
                    kill_marker: &mut sim.kill_marker,
                    damage_flash: &mut sim.damage_flash,
                    kill_feed: &mut sim.kill_feed,
                    damage_sources: &mut sim.damage_sources,
                    score_popups: &mut sim.score_popups,
                    listener_pos: Vec3::ZERO,
                    listener_right: Vec3::X,
                    sounds: &mut sounds,
                    pending_haptic: &mut haptic,
                    death_info: &mut sim.death_info,
                };
                sim.mp.handle_server_msg(
                    ServerMsg::HitConfirm {
                        attacker_id: 2,
                        victim_id: 1,
                        new_hp: 0,
                        new_shield: 0,
                        killed: true,
                        headshot: false,
                    },
                    &mut hooks,
                );
            }
            assert_eq!(sim.game_phase, GamePhase::Respawn);
            assert!(sim.world.player().in_tank_id.is_none());
            let tank_after = sim.world.tank_by_id(tid).unwrap();
            assert!(!tank_after.alive);
            assert_ne!(tank_after.pilot, PilotKind::Player);
            assert!(sim.world.explosions.len() > exp_before);
        }

        // Pause -> [L] Leave Match cleanly disconnects back to Title
        sim.game_phase = GamePhase::Paused;
        let mut lkey = InputState::default();
        lkey.set_key(Key::L, true);
        sim.step(1.0 / 60.0, &lkey);
        assert_eq!(sim.game_phase, GamePhase::Title);
        assert!(!sim.mp.is_online_match());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "renders 4x 1920x1080 Metal visual QA captures for PRD 048"]
    fn render_prd048_visual_qa_captures() {
        use std::path::PathBuf;

        use crate::net::protocol::{CpSnap, MATCH_PHASE_PLAYING, MAX_CPS};
        use crate::procgen;
        use crate::render::Renderer;
        use crate::sim::Simulation;
        use crate::types::{LobbyRoomRow, MpRosterRow, TelemetrySnapshot};

        let out_dir = std::env::var("PRD048_QA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("prd048_qa"));
        std::fs::create_dir_all(&out_dir).expect("create QA dir");

        let mut sim = Simulation::new(42);
        let meshes = procgen::build_all_meshes(&sim.world.map);
        let mut renderer = Renderer::new(1920, 1080, true).expect("headless Metal renderer");
        renderer.upload_meshes(&meshes);
        let tel = TelemetrySnapshot {
            fps: 240.0,
            frame_ms: 4.1,
            ..TelemetrySnapshot::default()
        };
        let aspect = 1920.0 / 1080.0;

        // 1. Title screen with [P] ONLINE
        sim.game_phase = GamePhase::Title;
        sim.time = 2.0;
        let s1 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s1.camera_eye, s1.camera_altitude);
        renderer
            .render_to_png(&s1, &out_dir.join("01_title_with_online.png"))
            .expect("render 01");

        // 2. Online Multiplayer Lobby (with live Cloud Run /health ping!)
        sim.game_phase = GamePhase::Lobby;
        sim.mp.enter_lobby();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
        while std::time::Instant::now() < deadline && !sim.mp.lobby.server_online {
            sim.mp.poll_lobby(0.016, 0, true);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        sim.mp.lobby.callsign = encode_ascii_fixed("ORBITAL_ACE");
        sim.mp.lobby.code_input = encode_ascii_fixed("XK42");
        sim.mp.lobby.code_len = 4;
        sim.mp.lobby.code_focused = true;
        sim.mp.lobby.hovered_room = Some(0);
        if sim.mp.lobby.rooms.is_empty() {
            sim.mp.lobby.rooms = vec![
                LobbyRoomRow {
                    code: encode_ascii_fixed("XK42"),
                    biome: 0,
                    density: 1,
                    map_size: 1,
                    players: 6,
                    max_players: 16,
                    vanguard_tickets: 178,
                    dominion_tickets: 164,
                    phase: 0,
                },
                LobbyRoomRow {
                    code: encode_ascii_fixed("CR77"),
                    biome: 1,
                    density: 2,
                    map_size: 0,
                    players: 4,
                    max_players: 16,
                    vanguard_tickets: 142,
                    dominion_tickets: 139,
                    phase: 0,
                },
                LobbyRoomRow {
                    code: encode_ascii_fixed("VL91"),
                    biome: 2,
                    density: 0,
                    map_size: 2,
                    players: 10,
                    max_players: 16,
                    vanguard_tickets: 214,
                    dominion_tickets: 198,
                    phase: 0,
                },
            ];
        }
        let s2 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s2.camera_eye, s2.camera_altitude);
        renderer
            .render_to_png(&s2, &out_dir.join("02_online_lobby.png"))
            .expect("render 02");

        // 3. In-match multiplayer combat with remote foot troopers + starfighter + hover tank + nametags
        sim.game_phase = GamePhase::Playing;
        sim.cursor_locked = false;
        sim.mp.active = true;
        sim.mp.joined = true;
        sim.mp.local_player_id = 1;
        sim.mp.room_code = encode_ascii_fixed("XK42");
        sim.mp.lobby.server_rtt_ms = 88;
        sim.mp.mp_time = 2.0;

        // Place player on clean open ridge ahead of spawn CP so remote human units & vehicles are unobstructed
        let start_fwd = sim.world.player().forward_horizontal();
        let start_pos = sim.world.player().position + start_fwd * 46.0;
        let ground_y = sim.world.map.terrain_height(start_pos.x, start_pos.z);
        sim.world.player_mut().position = Vec3::new(start_pos.x, ground_y, start_pos.z);
        sim.suppress_local_ai_bots();
        for k in &mut sim.world.hover_tanks {
            k.alive = false;
        }
        for f in &mut sim.world.starfighters {
            f.alive = false;
        }

        let p_pos = sim.world.player().position;
        let p_fwd = sim.world.player().forward_horizontal();
        let p_right = sim.world.player().right_horizontal();
        let ally_pos = p_pos + p_fwd * 14.0 - p_right * 6.5;
        let enemy_foot_pos = p_pos + p_fwd * 19.0 + p_right * 5.0;
        let enemy_tank_pos = p_pos + p_fwd * 32.0 - p_right * 11.0;
        let enemy_ship_pos = p_pos + p_fwd * 58.0 + Vec3::new(0.0, 14.0, 0.0) + p_right * 16.0;

        let mut ally = make_snap(
            2,
            [
                ally_pos.x,
                sim.world.map.terrain_height(ally_pos.x, ally_pos.z) + 1.8,
                ally_pos.z,
            ],
            [2.0, 0.0, -3.0],
            sim.world.player().yaw + 0.35,
        );
        ally.callsign = encode_ascii_fixed("WINGMAN_07");
        ally.faction = FACTION_VANGUARD;
        ally.class_id = 4; // Jet
        ally.state_flags = STATE_ALIVE | STATE_JETPACK | STATE_FIRING;

        let mut foe = make_snap(
            3,
            [
                enemy_foot_pos.x,
                sim.world
                    .map
                    .terrain_height(enemy_foot_pos.x, enemy_foot_pos.z),
                enemy_foot_pos.z,
            ],
            [-2.5, 0.0, 1.0],
            sim.world.player().yaw + PI - 0.25,
        );
        foe.callsign = encode_ascii_fixed("IRON_VEX");
        foe.faction = FACTION_DOMINION;
        foe.class_id = 1; // Heavy with forearm riot shield!
        foe.hp = 92;
        foe.max_hp = 172;
        foe.state_flags = STATE_ALIVE | STATE_RIOT_SHIELD | STATE_FIRING;

        let mut tank = make_snap(
            4,
            [
                enemy_tank_pos.x,
                sim.world
                    .map
                    .terrain_height(enemy_tank_pos.x, enemy_tank_pos.z)
                    + 0.4,
                enemy_tank_pos.z,
            ],
            [3.0, 0.0, -1.0],
            sim.world.player().yaw + 2.35,
        );
        tank.callsign = encode_ascii_fixed("SIEGE_KARL");
        tank.faction = FACTION_DOMINION;
        tank.hp = 260;
        tank.max_hp = 400;
        tank.vehicle_kind = VEHICLE_HOVER_TANK;

        let mut fighter = make_snap(
            5,
            enemy_ship_pos.to_array(),
            [-40.0, -2.0, 15.0],
            sim.world.player().yaw + 2.65,
        );
        fighter.callsign = encode_ascii_fixed("RED_BARON");
        fighter.faction = FACTION_DOMINION;
        fighter.hp = 140;
        fighter.max_hp = 200;
        fighter.vehicle_kind = VEHICLE_STARFIGHTER;

        sim.mp.remotes = vec![
            RemotePlayerInterp::from_snap(&ally, 1.92),
            RemotePlayerInterp::from_snap(&foe, 1.92),
            RemotePlayerInterp::from_snap(&tank, 1.92),
            RemotePlayerInterp::from_snap(&fighter, 1.92),
        ];
        sim.mp.roster = vec![
            MpRosterRow {
                callsign: encode_ascii_fixed("ORBITAL_ACE"),
                faction: FACTION_VANGUARD,
                kills: 8,
                deaths: 2,
                ping_ms: sim.mp.ping_ms(),
                is_local: true,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("WINGMAN_07"),
                faction: FACTION_VANGUARD,
                kills: 5,
                deaths: 3,
                ping_ms: 72,
                is_local: false,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("IRON_VEX"),
                faction: FACTION_DOMINION,
                kills: 6,
                deaths: 4,
                ping_ms: 96,
                is_local: false,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("SIEGE_KARL"),
                faction: FACTION_DOMINION,
                kills: 4,
                deaths: 3,
                ping_ms: 112,
                is_local: false,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("RED_BARON"),
                faction: FACTION_DOMINION,
                kills: 7,
                deaths: 5,
                ping_ms: 84,
                is_local: false,
            },
        ];
        sim.kill_feed = vec![
            KillFeedEntry {
                text: "ORBITAL_ACE -> IRON_VEX".to_string(),
                faction: Faction::Vanguard,
                age_sec: 1.0,
            },
            KillFeedEntry {
                text: "WINGMAN_07: ATTACK OBJECTIVE".to_string(),
                faction: Faction::Vanguard,
                age_sec: 0.4,
            },
            KillFeedEntry {
                text: "RED_BARON [HS] TROOPER".to_string(),
                faction: Faction::Dominion,
                age_sec: 0.1,
            },
        ];
        let _ = (CpSnap::default(), MATCH_PHASE_PLAYING, MAX_CPS);
        let s3 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s3.camera_eye, s3.camera_altitude);
        renderer
            .render_to_png(&s3, &out_dir.join("03_mp_combat_nametags.png"))
            .expect("render 03");

        // 4. Online Pause Menu with Room Code, [L] LEAVE MATCH, and human scoreboard roster
        sim.game_phase = GamePhase::Paused;
        sim.hovered_menu_btn = Some(2);
        let s4 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s4.camera_eye, s4.camera_altitude);
        renderer
            .render_to_png(&s4, &out_dir.join("04_mp_pause_scoreboard.png"))
            .expect("render 04");
    }

    #[test]
    fn multiplayer_death_attribution_captures_callsign_vehicle_headshot_and_kill_event_enrichment()
    {
        use crate::sim::Simulation;

        let mut sim = Simulation::new(42);
        sim.game_phase = GamePhase::Playing;
        sim.mp.active = true;
        sim.mp.joined = true;
        sim.mp.local_player_id = 1;
        sim.mp.mp_time = 4.0;
        sim.world.player_mut().alive = true;

        let mut baron = make_snap(5, [40.0, 120.0, -30.0], [0.0, 0.0, -80.0], 0.0);
        baron.callsign = encode_ascii_fixed("RED_BARON");
        baron.faction = FACTION_DOMINION;
        baron.vehicle_kind = VEHICLE_STARFIGHTER;
        sim.mp.remotes = vec![RemotePlayerInterp::from_snap(&baron, 3.92)];

        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::HitConfirm {
                    attacker_id: 5,
                    victim_id: 1,
                    new_hp: 0,
                    new_shield: 0,
                    killed: true,
                    headshot: true,
                },
                &mut hooks,
            );
            sim.mp.handle_server_msg(
                ServerMsg::KillEvent {
                    killer_id: 5,
                    killer_name: encode_ascii_fixed("RED_BARON"),
                    victim_id: 1,
                    victim_name: encode_ascii_fixed("ORBITAL_ACE"),
                    killer_faction: FACTION_DOMINION,
                    victim_faction: FACTION_VANGUARD,
                    headshot: true,
                },
                &mut hooks,
            );
        }

        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert!(sim.death_info.active);
        assert_eq!(sim.death_info.killer_str(), "RED_BARON");
        assert_eq!(sim.death_info.cause_str(), "DOMINION STARFIGHTER");
        assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
        assert!(sim.death_info.is_human_player);
        assert!(sim.death_info.headshot);

        // Enrichment case: HitConfirm arrives when attacker isn't in `remotes` yet -> fallback,
        // then KillEvent arrives immediately after and enriches with authoritative callsign & headshot!
        sim.death_info.clear();
        sim.mp.remotes.clear();
        sim.game_phase = GamePhase::Playing;
        sim.world.player_mut().alive = true;
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::HitConfirm {
                    attacker_id: 9,
                    victim_id: 1,
                    new_hp: 0,
                    new_shield: 0,
                    killed: true,
                    headshot: false,
                },
                &mut hooks,
            );
            assert_eq!(hooks.death_info.killer_str(), "ENEMY PLAYER");
            assert!(hooks.death_info.is_human_player);

            sim.mp.handle_server_msg(
                ServerMsg::KillEvent {
                    killer_id: 9,
                    killer_name: encode_ascii_fixed("IRON_VEX"),
                    victim_id: 1,
                    victim_name: encode_ascii_fixed("ORBITAL_ACE"),
                    killer_faction: FACTION_DOMINION,
                    victim_faction: FACTION_VANGUARD,
                    headshot: true,
                },
                &mut hooks,
            );
        }
        assert_eq!(sim.death_info.killer_str(), "IRON_VEX");
        assert_eq!(sim.death_info.killer_faction, Faction::Dominion);
        assert!(sim.death_info.is_human_player);
        assert!(sim.death_info.headshot);
    }

    #[test]
    fn online_intermission_map_config_ready_and_mid_match_side_switch_flow() {
        use crate::sim::Simulation;
        use crate::types::{InputState, Key, TelemetrySnapshot};

        let mut sim = Simulation::new(42);
        sim.mp.active = true;
        sim.mp.joined = true;
        sim.mp.local_player_id = 1;
        sim.mp.assigned_faction = FACTION_VANGUARD;
        sim.mp.room_code = encode_ascii_fixed("XK42");
        sim.mp.roster = vec![
            MpRosterRow {
                callsign: encode_ascii_fixed("LOCAL_ACE"),
                faction: FACTION_VANGUARD,
                kills: 6,
                deaths: 2,
                ping_ms: 44,
                is_local: true,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("IRON_VEX"),
                faction: FACTION_DOMINION,
                kills: 5,
                deaths: 3,
                ping_ms: 72,
                is_local: false,
            },
        ];

        // 1. Enter Online Victory Intermission with synced RoomConfigState
        sim.game_phase = GamePhase::Victory;
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::RoomConfigState {
                    seed: 43,
                    biome: 0,
                    archetype: 0,
                    density: 1,
                    map_size: 1,
                    weather: 0,
                    map_locked: false,
                    intermission_secs: 14,
                    ready_count: 0,
                    total_players: 2,
                },
                &mut hooks,
            );
        }
        assert!(!sim.mp.room_config.map_locked);
        assert_eq!(sim.mp.room_config.intermission_secs, 14);

        // Cycle Biome [B], Mode [D], Size [S], Terrain [M], Weather [W], Seed [N], Ready [Enter]
        for k in [Key::B, Key::D, Key::S, Key::M, Key::W, Key::N, Key::Enter] {
            let mut inp = InputState::default();
            inp.set_key(k, true);
            sim.step(1.0 / 60.0, &inp);
        }
        assert_eq!(sim.mp.room_config.biome, 1);
        assert_eq!(sim.mp.room_config.density, 2); // Mixed -> Indoor
        assert_eq!(sim.mp.room_config.map_size, 2); // Medium -> Large
        assert_eq!(sim.mp.room_config.archetype, 1);
        assert_eq!(sim.mp.room_config.weather, 1);
        assert_ne!(sim.mp.room_config.seed, 43);
        assert!(sim.mp.room_config.local_ready);

        // Switch side during Intermission -> updates faction & stays in Intermission
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::SideChanged {
                    player_id: 1,
                    new_faction: FACTION_DOMINION,
                },
                &mut hooks,
            );
        }
        sim.step(1.0 / 60.0, &InputState::default());
        assert_eq!(sim.game_phase, GamePhase::Victory);
        assert_eq!(sim.world.player().faction, Faction::Dominion);

        // 2. MatchReset rebuilds world with the EXACT agreed-upon map & player's chosen side!
        let rev_before = sim.map_generation_rev;
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::MatchReset {
                    new_seed: 901,
                    biome: 3,     // VerdantHigh
                    archetype: 4, // MountainPass
                    density: 1,   // Mixed
                    map_size: 2,  // Large (7 CPs)
                    weather: 1,   // Rainstorm
                    winner_faction: FACTION_VANGUARD,
                },
                &mut hooks,
            );
        }
        sim.step(1.0 / 60.0, &InputState::default());
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert!(sim.map_generation_rev > rev_before);
        assert_eq!(sim.world.seed, 901);
        assert_eq!(sim.world.map.biome, BiomeId::VerdantHigh);
        assert_eq!(sim.world.map.archetype, MapArchetype::MountainPass);
        assert_eq!(sim.world.map.map_size, MapSize::Large);
        assert_eq!(sim.world.player().faction, Faction::Dominion);
        assert!(sim.mp.room_config.map_locked);

        // 3. Mid-match side switch from Online Pause while unlocked Infiltrator -> remaps to Aegis & enters Respawn!
        sim.unlocked_infiltrator = true;
        sim.selected_class = InfantryClass::Infiltrator;
        sim.game_phase = GamePhase::Paused;
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::SideChanged {
                    player_id: 1,
                    new_faction: FACTION_VANGUARD,
                },
                &mut hooks,
            );
        }
        sim.step(1.0 / 60.0, &InputState::default());
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.world.player().faction, Faction::Vanguard);
        assert_eq!(sim.selected_class, InfantryClass::Aegis);
        assert!(!sim.world.player().alive);
        assert_eq!(sim.world.player().respawn_timer, 0.0);
        assert!(!sim.death_info.active);
        assert_eq!(
            sim.world.command_posts[sim.selected_spawn_cp].owner,
            Faction::Vanguard
        );

        // 4. Online Respawn preserves death timer when switching sides while already dead
        sim.world.player_mut().respawn_timer = 2.4;
        {
            let mut sounds = Vec::new();
            let mut haptic = PendingHaptics::default();
            let mut hooks = MpSimHooks {
                world: &mut sim.world,
                game_phase: &mut sim.game_phase,
                vanguard_tickets: &mut sim.vanguard_tickets,
                dominion_tickets: &mut sim.dominion_tickets,
                player_kills: &mut sim.player_kills,
                player_score: &mut sim.player_score,
                hit_marker: &mut sim.hit_marker,
                kill_marker: &mut sim.kill_marker,
                damage_flash: &mut sim.damage_flash,
                kill_feed: &mut sim.kill_feed,
                damage_sources: &mut sim.damage_sources,
                score_popups: &mut sim.score_popups,
                listener_pos: Vec3::ZERO,
                listener_right: Vec3::X,
                sounds: &mut sounds,
                pending_haptic: &mut haptic,
                death_info: &mut sim.death_info,
            };
            sim.mp.handle_server_msg(
                ServerMsg::SideChanged {
                    player_id: 1,
                    new_faction: FACTION_DOMINION,
                },
                &mut hooks,
            );
        }
        sim.step(1.0 / 60.0, &InputState::default());
        assert_eq!(sim.game_phase, GamePhase::Respawn);
        assert_eq!(sim.world.player().faction, Faction::Dominion);
        assert_eq!(sim.selected_class, InfantryClass::Infiltrator);
        assert!(sim.world.player().respawn_timer > 2.0);
        assert_eq!(
            sim.world.command_posts[sim.selected_spawn_cp].owner,
            Faction::Dominion
        );

        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!(snap.hud.mp_online);
        assert!(snap.hud.mp_room_config.map_locked);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "renders 3x 1920x1080 Metal visual QA captures for PRD 053"]
    fn render_prd053_visual_qa_captures() {
        use std::path::PathBuf;

        use crate::procgen;
        use crate::render::Renderer;
        use crate::sim::Simulation;
        use crate::types::{DeathAttribution, MpRoomConfig, MpRosterRow, TelemetrySnapshot};

        let out_dir = std::env::var("PRD053_QA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("prd053_qa"));
        std::fs::create_dir_all(&out_dir).expect("create QA dir");

        let mut sim = Simulation::new_with_overrides(
            42,
            MapOverrides {
                biome: Some(BiomeId::VerdantHigh),
                archetype: Some(MapArchetype::MountainPass),
                building_density: Some(BuildingDensity::Mixed),
                map_size: Some(MapSize::Medium),
                weather: Some(WeatherKind::Clear),
                ..MapOverrides::default()
            },
        );
        let meshes = procgen::build_all_meshes(&sim.world.map);
        let mut renderer = Renderer::new(1920, 1080, true).expect("headless Metal renderer");
        renderer.upload_meshes(&meshes);
        let tel = TelemetrySnapshot {
            fps: 240.0,
            frame_ms: 4.1,
            ..TelemetrySnapshot::default()
        };
        let aspect = 1920.0 / 1080.0;

        sim.mp.active = true;
        sim.mp.joined = true;
        sim.mp.local_player_id = 1;
        sim.mp.assigned_faction = FACTION_VANGUARD;
        sim.mp.room_code = encode_ascii_fixed("XK42");
        sim.mp.lobby.server_rtt_ms = 52;
        sim.mp.roster = vec![
            MpRosterRow {
                callsign: encode_ascii_fixed("ORBITAL_ACE"),
                faction: FACTION_VANGUARD,
                kills: 14,
                deaths: 3,
                ping_ms: 52,
                is_local: true,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("WINGMAN_07"),
                faction: FACTION_VANGUARD,
                kills: 9,
                deaths: 4,
                ping_ms: 64,
                is_local: false,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("IRON_VEX"),
                faction: FACTION_DOMINION,
                kills: 11,
                deaths: 5,
                ping_ms: 78,
                is_local: false,
            },
            MpRosterRow {
                callsign: encode_ascii_fixed("RED_BARON"),
                faction: FACTION_DOMINION,
                kills: 8,
                deaths: 6,
                ping_ms: 86,
                is_local: false,
            },
        ];

        // 1. Online Between-Rounds Intermission Menu (Victory, MAP CONFIG: OPEN)
        sim.game_phase = GamePhase::Victory;
        sim.vanguard_tickets = 142;
        sim.dominion_tickets = 0;
        sim.player_kills = 14;
        sim.player_captures = 4;
        sim.player_subsystems_destroyed = 1;
        sim.hovered_menu_btn = Some(crate::types::menu_layout::IntermissionButton::Ready as u8);
        sim.mp.room_config = MpRoomConfig {
            seed: 43,
            biome: 3,     // Verdant Highlands
            archetype: 4, // Mountain Pass
            density: 1,   // Mixed
            map_size: 1,  // Medium
            weather: 0,   // Clear Skies
            map_locked: false,
            intermission_secs: 12,
            ready_count: 1,
            total_players: 4,
            local_ready: false,
        };
        let s1 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s1.camera_eye, s1.camera_altitude);
        renderer
            .render_to_png(&s1, &out_dir.join("01_online_intermission_menu.png"))
            .expect("render 01");

        // 2. Online Pause Menu showing [F] SWITCH TO DOMINION, MAP LOCKED IN MATCH, Room Code, Roster
        sim.game_phase = GamePhase::Paused;
        sim.vanguard_tickets = 164;
        sim.dominion_tickets = 148;
        sim.mp.room_config.map_locked = true;
        sim.mp.room_config.intermission_secs = 0;
        sim.hovered_menu_btn = Some(crate::types::menu_layout::OnlinePauseButton::SwitchSide as u8);
        let s2 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s2.camera_eye, s2.camera_altitude);
        renderer
            .render_to_png(&s2, &out_dir.join("02_online_pause_side_switch.png"))
            .expect("render 02");

        // 3. Online Redeployment screen showing [F] SWITCH TO DOMINION + Killer Card + Class Grid
        sim.game_phase = GamePhase::Respawn;
        sim.world.player_mut().alive = false;
        sim.world.player_mut().respawn_timer = 1.6;
        sim.hovered_menu_btn = Some(1);
        sim.death_info = DeathAttribution::new(
            "RED_BARON",
            "DOMINION STARFIGHTER",
            Faction::Dominion,
            true,
            true,
        );
        let s3 = sim.build_snapshot(&tel, aspect);
        renderer.update_grass(&sim.world, s3.camera_eye, s3.camera_altitude);
        renderer
            .render_to_png(&s3, &out_dir.join("03_online_respawn_side_switch.png"))
            .expect("render 03");
    }
}
