//! Shared compact little-endian binary wire protocol v1 for Orbital Front multiplayer.
//!
//! This file is kept **byte-for-byte identical** between `src/net/protocol.rs` (client)
//! and `server/src/protocol.rs` (authoritative server), enforced in CI via `diff -u`.
//!
//! Design invariants:
//! - Zero external crates (pure Rust `std`).
//! - Zero float formatting (`flt2dec`-free) so client release binary stays lean.
//! - Strict bounds checking on every decode path; never panics on malformed or truncated input.
//! - Pure uppercase ASCII (`32..=95`) for all callsigns, room codes, tactical pings, and errors.

#![allow(dead_code)]

pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_PACKET_BYTES: usize = 4096;
pub const MAX_CPS: usize = 9;
pub const CALLSIGN_LEN: usize = 16;
pub const ROOM_CODE_LEN: usize = 6;
pub const ERROR_MSG_LEN: usize = 48;
pub const MAX_SNAPSHOT_PLAYERS: usize = 32;
pub const REMOTE_PLAYER_SNAP_BYTES: usize = 74;

// Player state_flags bitmask (u16)
pub const STATE_ALIVE: u16 = 1 << 0;
pub const STATE_JETPACK: u16 = 1 << 1;
pub const STATE_CLOAKED: u16 = 1 << 2;
pub const STATE_RIOT_SHIELD: u16 = 1 << 3;
pub const STATE_FIRING: u16 = 1 << 4;
pub const STATE_SPRINTING: u16 = 1 << 5;
pub const STATE_CROUCH_OR_DASH: u16 = 1 << 6;

// Faction wire IDs
pub const FACTION_VANGUARD: u8 = 0;
pub const FACTION_DOMINION: u8 = 1;
pub const FACTION_AUTO: u8 = 2;
pub const FACTION_NEUTRAL: u8 = 2;

// Vehicle wire IDs
pub const VEHICLE_FOOT: u8 = 0;
pub const VEHICLE_STARFIGHTER: u8 = 1;
pub const VEHICLE_HOVER_TANK: u8 = 2;

// Match phase wire IDs
pub const MATCH_PHASE_PLAYING: u8 = 0;
pub const MATCH_PHASE_VANGUARD_WIN: u8 = 1;
pub const MATCH_PHASE_DOMINION_WIN: u8 = 2;

// Server error codes
pub const ERR_BAD_PROTOCOL: u8 = 1;
pub const ERR_ROOM_FULL: u8 = 2;
pub const ERR_ROOM_NOT_FOUND: u8 = 3;
pub const ERR_INVALID_MSG: u8 = 4;
pub const ERR_NOT_JOINED: u8 = 5;
pub const ERR_RATE_LIMITED: u8 = 6;
pub const ERR_MAP_LOCKED: u8 = 7;
pub const ERR_TEAM_FULL: u8 = 8;

/// Preset tactical radio ping strings (pure uppercase ASCII `32..=95`).
pub const CHAT_PRESETS: [&str; 5] = [
    "ATTACK OBJECTIVE",
    "DEFEND BASE",
    "NEED BACKUP",
    "INCOMING AIR",
    "GOOD GAME",
];

#[inline]
pub const fn chat_preset_text(preset_id: u8) -> &'static str {
    let idx = if (preset_id as usize) < CHAT_PRESETS.len() {
        preset_id as usize
    } else {
        0
    };
    CHAT_PRESETS[idx]
}

// ClientMsg wire tags
const C2S_JOIN: u8 = 1;
const C2S_PLAYER_STATE: u8 = 2;
const C2S_FIRE_EVENT: u8 = 3;
const C2S_DAMAGE_CLAIM: u8 = 4;
const C2S_CP_ACTION: u8 = 5;
const C2S_RESPAWN_REQ: u8 = 6;
const C2S_CHAT_PING: u8 = 7;
const C2S_PING: u8 = 8;
const C2S_ROOM_CONFIG_REQ: u8 = 9;
const C2S_SWITCH_SIDE_REQ: u8 = 10;
const C2S_INTERMISSION_READY: u8 = 11;

// ServerMsg wire tags
const S2C_WELCOME: u8 = 1;
const S2C_WORLD_SNAPSHOT: u8 = 2;
const S2C_REMOTE_FIRE: u8 = 3;
const S2C_HIT_CONFIRM: u8 = 4;
const S2C_KILL_EVENT: u8 = 5;
const S2C_PLAYER_JOINED: u8 = 6;
const S2C_PLAYER_LEFT: u8 = 7;
const S2C_TACTICAL_PING: u8 = 8;
const S2C_PONG: u8 = 9;
const S2C_MATCH_RESET: u8 = 10;
const S2C_ERROR: u8 = 11;
const S2C_ROOM_CONFIG_STATE: u8 = 12;
const S2C_SIDE_CHANGED: u8 = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    PacketTooLarge,
    Truncated,
    TrailingBytes,
    UnsupportedVersion(u8),
    UnknownTag(u8),
    InvalidBool(u8),
    NonFiniteFloat,
    InvalidField,
}

impl ProtocolError {
    pub const fn as_ascii(self) -> &'static str {
        match self {
            Self::PacketTooLarge => "PACKET TOO LARGE",
            Self::Truncated => "PACKET TRUNCATED",
            Self::TrailingBytes => "TRAILING PACKET BYTES",
            Self::UnsupportedVersion(_) => "UNSUPPORTED PROTOCOL VERSION",
            Self::UnknownTag(_) => "UNKNOWN MESSAGE TAG",
            Self::InvalidBool(_) => "INVALID BOOLEAN FIELD",
            Self::NonFiniteFloat => "NON-FINITE FLOAT FIELD",
            Self::InvalidField => "INVALID FIELD VALUE",
        }
    }
}

/// Sanitizes a single byte into pure uppercase ASCII (`32..=95`).
/// Lowercase `a..=z` folds to `A..=Z`; tabs map to space; all other bytes are dropped.
#[inline]
pub const fn sanitize_ascii_byte(b: u8) -> Option<u8> {
    if b >= b'a' && b <= b'z' {
        Some(b - 32)
    } else if b >= 32 && b <= 95 {
        Some(b)
    } else if b == b'\t' {
        Some(b' ')
    } else {
        None
    }
}

/// Encodes `input` into a fixed-size, zero-padded buffer containing strictly uppercase
/// ASCII bytes (`32..=95`) with leading/trailing spaces trimmed.
pub fn encode_ascii_fixed<const N: usize>(input: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let mut len = 0usize;
    let mut started = false;
    for &b in input.as_bytes() {
        let Some(clean) = sanitize_ascii_byte(b) else {
            continue;
        };
        if !started && clean == b' ' {
            continue;
        }
        started = true;
        if len >= N {
            break;
        }
        out[len] = clean;
        len += 1;
    }
    while len > 0 && out[len - 1] == b' ' {
        len -= 1;
        out[len] = 0;
    }
    out
}

/// Decodes a zero-padded fixed ASCII wire buffer into a sanitized uppercase ASCII `String`.
pub fn decode_ascii_str(buf: &[u8]) -> String {
    let mut out = Vec::with_capacity(buf.len());
    let mut started = false;
    for &b in buf {
        if b == 0 {
            break;
        }
        let Some(clean) = sanitize_ascii_byte(b) else {
            continue;
        };
        if !started && clean == b' ' {
            continue;
        }
        started = true;
        out.push(clean);
    }
    while out.last() == Some(&b' ') {
        out.pop();
    }
    // Safety: every pushed byte is strictly within ASCII `32..=95`, which is valid UTF-8.
    String::from_utf8(out).unwrap_or_default()
}

/// Sanitizes an untrusted fixed byte array in place so all non-zero bytes are strictly `32..=95`
/// and all trailing bytes after the first `0` are `0`.
pub fn sanitize_ascii_array<const N: usize>(raw: [u8; N]) -> [u8; N] {
    let mut out = [0u8; N];
    let mut len = 0usize;
    let mut started = false;
    for &b in &raw {
        if b == 0 {
            break;
        }
        let Some(clean) = sanitize_ascii_byte(b) else {
            continue;
        };
        if !started && clean == b' ' {
            continue;
        }
        started = true;
        if len >= N {
            break;
        }
        out[len] = clean;
        len += 1;
    }
    while len > 0 && out[len - 1] == b' ' {
        len -= 1;
        out[len] = 0;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpSnap {
    pub owner: u8,
    /// Encoded capture progress in `0..=200`: `0` = `-1.0` (Dominion), `100` = `0.0` (Neutral),
    /// `200` = `+1.0` (Vanguard).
    pub progress: u8,
    pub contested: u8,
}

impl CpSnap {
    #[inline]
    pub fn progress_from_f32(v: f32) -> u8 {
        let clamped = if v.is_finite() {
            v.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let scaled = ((clamped + 1.0) * 100.0 + 0.5) as i32;
        scaled.clamp(0, 200) as u8
    }

    #[inline]
    pub fn progress_f32(self) -> f32 {
        (self.progress.min(200) as f32 * 0.01) - 1.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RemotePlayerSnap {
    pub player_id: u16,
    pub callsign: [u8; CALLSIGN_LEN],
    pub faction: u8,
    pub class_id: u8,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub state_flags: u16,
    pub hp: u16,
    pub max_hp: u16,
    pub shield: u16,
    pub max_shield: u16,
    pub vehicle_kind: u8,
    pub anim_phase: u8,
    pub kills: u16,
    pub deaths: u16,
    pub score: u32,
    pub ping_ms: u16,
}

impl Default for RemotePlayerSnap {
    fn default() -> Self {
        Self {
            player_id: 0,
            callsign: [0; CALLSIGN_LEN],
            faction: FACTION_VANGUARD,
            class_id: 0,
            pos: [0.0; 3],
            vel: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            state_flags: 0,
            hp: 0,
            max_hp: 100,
            shield: 0,
            max_shield: 40,
            vehicle_kind: VEHICLE_FOOT,
            anim_phase: 0,
            kills: 0,
            deaths: 0,
            score: 0,
            ping_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientMsg {
    Join {
        callsign: [u8; CALLSIGN_LEN],
        room_code: [u8; ROOM_CODE_LEN],
        /// `0 = Vanguard`, `1 = Dominion`, `2 = Auto`.
        faction_pref: u8,
        class_id: u8,
    },
    PlayerState {
        seq: u32,
        pos: [f32; 3],
        vel: [f32; 3],
        yaw: f32,
        pitch: f32,
        state_flags: u16,
        class_id: u8,
        hp: u16,
        shield: u16,
        vehicle_kind: u8,
        anim_phase: u8,
    },
    FireEvent {
        seq: u32,
        origin: [f32; 3],
        dir: [f32; 3],
        weapon_kind: u8,
        faction: u8,
        speed: f32,
        damage: f32,
    },
    DamageClaim {
        target_player_id: u16,
        damage: u16,
        headshot: bool,
        weapon_kind: u8,
    },
    CpAction {
        cp_index: u8,
        faction: u8,
        delta: f32,
    },
    RespawnReq {
        cp_index: u8,
        class_id: u8,
        faction: u8,
    },
    ChatPing {
        preset_id: u8,
    },
    Ping {
        client_time_ms: u32,
    },
    RoomConfigReq {
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
    },
    SwitchSideReq {
        /// `0 = Vanguard`, `1 = Dominion`.
        target_faction: u8,
    },
    IntermissionReady {
        ready: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerMsg {
    Welcome {
        player_id: u16,
        room_code: [u8; ROOM_CODE_LEN],
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
        assigned_faction: u8,
        tick_rate_hz: u8,
        server_time_ms: u32,
    },
    WorldSnapshot {
        tick: u32,
        vanguard_tickets: u16,
        dominion_tickets: u16,
        match_phase: u8,
        cp_count: u8,
        cps: [CpSnap; MAX_CPS],
        players: Vec<RemotePlayerSnap>,
    },
    RemoteFire {
        shooter_id: u16,
        origin: [f32; 3],
        dir: [f32; 3],
        weapon_kind: u8,
        faction: u8,
        speed: f32,
        damage: f32,
    },
    HitConfirm {
        attacker_id: u16,
        victim_id: u16,
        new_hp: u16,
        new_shield: u16,
        killed: bool,
        headshot: bool,
    },
    KillEvent {
        killer_id: u16,
        killer_name: [u8; CALLSIGN_LEN],
        victim_id: u16,
        victim_name: [u8; CALLSIGN_LEN],
        killer_faction: u8,
        victim_faction: u8,
        headshot: bool,
    },
    PlayerJoined {
        player_id: u16,
        callsign: [u8; CALLSIGN_LEN],
        faction: u8,
    },
    PlayerLeft {
        player_id: u16,
        callsign: [u8; CALLSIGN_LEN],
        faction: u8,
    },
    TacticalPing {
        sender_id: u16,
        sender_name: [u8; CALLSIGN_LEN],
        faction: u8,
        preset_id: u8,
    },
    Pong {
        client_time_ms: u32,
        server_time_ms: u32,
    },
    MatchReset {
        new_seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
        winner_faction: u8,
    },
    Error {
        code: u8,
        message: [u8; ERROR_MSG_LEN],
    },
    RoomConfigState {
        seed: u32,
        biome: u8,
        archetype: u8,
        density: u8,
        map_size: u8,
        weather: u8,
        map_locked: bool,
        intermission_secs: u8,
        ready_count: u8,
        total_players: u8,
    },
    SideChanged {
        player_id: u16,
        new_faction: u8,
    },
}

struct Writer<'a> {
    buf: &'a mut Vec<u8>,
}

impl<'a> Writer<'a> {
    #[inline]
    fn new(buf: &'a mut Vec<u8>, tag: u8) -> Self {
        buf.push(PROTOCOL_VERSION);
        buf.push(tag);
        Self { buf }
    }

    #[inline]
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    #[inline]
    fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    #[inline]
    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    fn f32(&mut self, v: f32) {
        let safe = if v.is_finite() { v } else { 0.0 };
        self.buf.extend_from_slice(&safe.to_le_bytes());
    }

    #[inline]
    fn vec3(&mut self, v: [f32; 3]) {
        self.f32(v[0]);
        self.f32(v[1]);
        self.f32(v[2]);
    }

    #[inline]
    fn bytes(&mut self, slice: &[u8]) {
        self.buf.extend_from_slice(slice);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    #[inline]
    fn new(bytes: &'a [u8]) -> Result<(Self, u8), ProtocolError> {
        if bytes.len() > MAX_PACKET_BYTES {
            return Err(ProtocolError::PacketTooLarge);
        }
        if bytes.len() < 2 {
            return Err(ProtocolError::Truncated);
        }
        let version = bytes[0];
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        let tag = bytes[1];
        Ok((Self { bytes, pos: 2 }, tag))
    }

    #[inline]
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    #[inline]
    fn finish(self) -> Result<(), ProtocolError> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(ProtocolError::TrailingBytes)
        }
    }

    #[inline]
    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtocolError> {
        let end = self.pos.checked_add(n).ok_or(ProtocolError::Truncated)?;
        if end > self.bytes.len() {
            return Err(ProtocolError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }

    #[inline]
    fn bool(&mut self) -> Result<bool, ProtocolError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(ProtocolError::InvalidBool(other)),
        }
    }

    #[inline]
    fn u16(&mut self) -> Result<u16, ProtocolError> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    #[inline]
    fn u32(&mut self) -> Result<u32, ProtocolError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    #[inline]
    fn f32(&mut self) -> Result<f32, ProtocolError> {
        let s = self.take(4)?;
        let v = f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        if !v.is_finite() {
            return Err(ProtocolError::NonFiniteFloat);
        }
        Ok(v)
    }

    #[inline]
    fn vec3(&mut self) -> Result<[f32; 3], ProtocolError> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }

    #[inline]
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        let s = self.take(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(s);
        Ok(out)
    }
}

impl ClientMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        self.encode_into(&mut out);
        out
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Join {
                callsign,
                room_code,
                faction_pref,
                class_id,
            } => {
                let mut w = Writer::new(out, C2S_JOIN);
                w.bytes(&sanitize_ascii_array(callsign));
                w.bytes(&sanitize_ascii_array(room_code));
                w.u8(faction_pref);
                w.u8(class_id);
            }
            Self::PlayerState {
                seq,
                pos,
                vel,
                yaw,
                pitch,
                state_flags,
                class_id,
                hp,
                shield,
                vehicle_kind,
                anim_phase,
            } => {
                let mut w = Writer::new(out, C2S_PLAYER_STATE);
                w.u32(seq);
                w.vec3(pos);
                w.vec3(vel);
                w.f32(yaw);
                w.f32(pitch);
                w.u16(state_flags);
                w.u8(class_id);
                w.u16(hp);
                w.u16(shield);
                w.u8(vehicle_kind);
                w.u8(anim_phase);
            }
            Self::FireEvent {
                seq,
                origin,
                dir,
                weapon_kind,
                faction,
                speed,
                damage,
            } => {
                let mut w = Writer::new(out, C2S_FIRE_EVENT);
                w.u32(seq);
                w.vec3(origin);
                w.vec3(dir);
                w.u8(weapon_kind);
                w.u8(faction);
                w.f32(speed);
                w.f32(damage);
            }
            Self::DamageClaim {
                target_player_id,
                damage,
                headshot,
                weapon_kind,
            } => {
                let mut w = Writer::new(out, C2S_DAMAGE_CLAIM);
                w.u16(target_player_id);
                w.u16(damage);
                w.bool(headshot);
                w.u8(weapon_kind);
            }
            Self::CpAction {
                cp_index,
                faction,
                delta,
            } => {
                let mut w = Writer::new(out, C2S_CP_ACTION);
                w.u8(cp_index);
                w.u8(faction);
                w.f32(delta);
            }
            Self::RespawnReq {
                cp_index,
                class_id,
                faction,
            } => {
                let mut w = Writer::new(out, C2S_RESPAWN_REQ);
                w.u8(cp_index);
                w.u8(class_id);
                w.u8(faction);
            }
            Self::ChatPing { preset_id } => {
                let mut w = Writer::new(out, C2S_CHAT_PING);
                w.u8(preset_id);
            }
            Self::Ping { client_time_ms } => {
                let mut w = Writer::new(out, C2S_PING);
                w.u32(client_time_ms);
            }
            Self::RoomConfigReq {
                seed,
                biome,
                archetype,
                density,
                map_size,
                weather,
            } => {
                let mut w = Writer::new(out, C2S_ROOM_CONFIG_REQ);
                w.u32(seed);
                w.u8(biome);
                w.u8(archetype);
                w.u8(density);
                w.u8(map_size);
                w.u8(weather);
            }
            Self::SwitchSideReq { target_faction } => {
                let mut w = Writer::new(out, C2S_SWITCH_SIDE_REQ);
                w.u8(target_faction);
            }
            Self::IntermissionReady { ready } => {
                let mut w = Writer::new(out, C2S_INTERMISSION_READY);
                w.bool(ready);
            }
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let (mut r, tag) = Reader::new(bytes)?;
        let msg = match tag {
            C2S_JOIN => {
                let callsign = sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?);
                let room_code = sanitize_ascii_array(r.fixed::<ROOM_CODE_LEN>()?);
                let faction_pref = r.u8()?;
                let class_id = r.u8()?;
                Self::Join {
                    callsign,
                    room_code,
                    faction_pref,
                    class_id,
                }
            }
            C2S_PLAYER_STATE => Self::PlayerState {
                seq: r.u32()?,
                pos: r.vec3()?,
                vel: r.vec3()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
                state_flags: r.u16()?,
                class_id: r.u8()?,
                hp: r.u16()?,
                shield: r.u16()?,
                vehicle_kind: r.u8()?,
                anim_phase: r.u8()?,
            },
            C2S_FIRE_EVENT => Self::FireEvent {
                seq: r.u32()?,
                origin: r.vec3()?,
                dir: r.vec3()?,
                weapon_kind: r.u8()?,
                faction: r.u8()?,
                speed: r.f32()?,
                damage: r.f32()?,
            },
            C2S_DAMAGE_CLAIM => Self::DamageClaim {
                target_player_id: r.u16()?,
                damage: r.u16()?,
                headshot: r.bool()?,
                weapon_kind: r.u8()?,
            },
            C2S_CP_ACTION => Self::CpAction {
                cp_index: r.u8()?,
                faction: r.u8()?,
                delta: r.f32()?,
            },
            C2S_RESPAWN_REQ => Self::RespawnReq {
                cp_index: r.u8()?,
                class_id: r.u8()?,
                faction: r.u8()?,
            },
            C2S_CHAT_PING => Self::ChatPing { preset_id: r.u8()? },
            C2S_PING => Self::Ping {
                client_time_ms: r.u32()?,
            },
            C2S_ROOM_CONFIG_REQ => Self::RoomConfigReq {
                seed: r.u32()?,
                biome: r.u8()?,
                archetype: r.u8()?,
                density: r.u8()?,
                map_size: r.u8()?,
                weather: r.u8()?,
            },
            C2S_SWITCH_SIDE_REQ => Self::SwitchSideReq {
                target_faction: r.u8()?,
            },
            C2S_INTERMISSION_READY => Self::IntermissionReady { ready: r.bool()? },
            other => return Err(ProtocolError::UnknownTag(other)),
        };
        r.finish()?;
        Ok(msg)
    }
}

impl ServerMsg {
    pub fn encode(&self) -> Vec<u8> {
        let cap = match self {
            Self::WorldSnapshot { players, .. } => 48 + players.len() * REMOTE_PLAYER_SNAP_BYTES,
            _ => 64,
        };
        let mut out = Vec::with_capacity(cap);
        self.encode_into(&mut out);
        out
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Self::Welcome {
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
                server_time_ms,
            } => {
                let mut w = Writer::new(out, S2C_WELCOME);
                w.u16(*player_id);
                w.bytes(&sanitize_ascii_array(*room_code));
                w.u32(*seed);
                w.u8(*biome);
                w.u8(*archetype);
                w.u8(*density);
                w.u8(*map_size);
                w.u8(*weather);
                w.u8(*assigned_faction);
                w.u8(*tick_rate_hz);
                w.u32(*server_time_ms);
            }
            Self::WorldSnapshot {
                tick,
                vanguard_tickets,
                dominion_tickets,
                match_phase,
                cp_count,
                cps,
                players,
            } => {
                let mut w = Writer::new(out, S2C_WORLD_SNAPSHOT);
                w.u32(*tick);
                w.u16(*vanguard_tickets);
                w.u16(*dominion_tickets);
                w.u8(*match_phase);
                w.u8((*cp_count).min(MAX_CPS as u8));
                for cp in cps {
                    w.u8(cp.owner);
                    w.u8(cp.progress);
                    w.u8(cp.contested);
                }
                let count = players.len().min(MAX_SNAPSHOT_PLAYERS);
                w.u8(count as u8);
                for p in &players[..count] {
                    w.u16(p.player_id);
                    w.bytes(&sanitize_ascii_array(p.callsign));
                    w.u8(p.faction);
                    w.u8(p.class_id);
                    w.vec3(p.pos);
                    w.vec3(p.vel);
                    w.f32(p.yaw);
                    w.f32(p.pitch);
                    w.u16(p.state_flags);
                    w.u16(p.hp);
                    w.u16(p.max_hp);
                    w.u16(p.shield);
                    w.u16(p.max_shield);
                    w.u8(p.vehicle_kind);
                    w.u8(p.anim_phase);
                    w.u16(p.kills);
                    w.u16(p.deaths);
                    w.u32(p.score);
                    w.u16(p.ping_ms);
                }
            }
            Self::RemoteFire {
                shooter_id,
                origin,
                dir,
                weapon_kind,
                faction,
                speed,
                damage,
            } => {
                let mut w = Writer::new(out, S2C_REMOTE_FIRE);
                w.u16(*shooter_id);
                w.vec3(*origin);
                w.vec3(*dir);
                w.u8(*weapon_kind);
                w.u8(*faction);
                w.f32(*speed);
                w.f32(*damage);
            }
            Self::HitConfirm {
                attacker_id,
                victim_id,
                new_hp,
                new_shield,
                killed,
                headshot,
            } => {
                let mut w = Writer::new(out, S2C_HIT_CONFIRM);
                w.u16(*attacker_id);
                w.u16(*victim_id);
                w.u16(*new_hp);
                w.u16(*new_shield);
                w.bool(*killed);
                w.bool(*headshot);
            }
            Self::KillEvent {
                killer_id,
                killer_name,
                victim_id,
                victim_name,
                killer_faction,
                victim_faction,
                headshot,
            } => {
                let mut w = Writer::new(out, S2C_KILL_EVENT);
                w.u16(*killer_id);
                w.bytes(&sanitize_ascii_array(*killer_name));
                w.u16(*victim_id);
                w.bytes(&sanitize_ascii_array(*victim_name));
                w.u8(*killer_faction);
                w.u8(*victim_faction);
                w.bool(*headshot);
            }
            Self::PlayerJoined {
                player_id,
                callsign,
                faction,
            } => {
                let mut w = Writer::new(out, S2C_PLAYER_JOINED);
                w.u16(*player_id);
                w.bytes(&sanitize_ascii_array(*callsign));
                w.u8(*faction);
            }
            Self::PlayerLeft {
                player_id,
                callsign,
                faction,
            } => {
                let mut w = Writer::new(out, S2C_PLAYER_LEFT);
                w.u16(*player_id);
                w.bytes(&sanitize_ascii_array(*callsign));
                w.u8(*faction);
            }
            Self::TacticalPing {
                sender_id,
                sender_name,
                faction,
                preset_id,
            } => {
                let mut w = Writer::new(out, S2C_TACTICAL_PING);
                w.u16(*sender_id);
                w.bytes(&sanitize_ascii_array(*sender_name));
                w.u8(*faction);
                w.u8(*preset_id);
            }
            Self::Pong {
                client_time_ms,
                server_time_ms,
            } => {
                let mut w = Writer::new(out, S2C_PONG);
                w.u32(*client_time_ms);
                w.u32(*server_time_ms);
            }
            Self::MatchReset {
                new_seed,
                biome,
                archetype,
                density,
                map_size,
                weather,
                winner_faction,
            } => {
                let mut w = Writer::new(out, S2C_MATCH_RESET);
                w.u32(*new_seed);
                w.u8(*biome);
                w.u8(*archetype);
                w.u8(*density);
                w.u8(*map_size);
                w.u8(*weather);
                w.u8(*winner_faction);
            }
            Self::Error { code, message } => {
                let mut w = Writer::new(out, S2C_ERROR);
                w.u8(*code);
                w.bytes(&sanitize_ascii_array(*message));
            }
            Self::RoomConfigState {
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
                let mut w = Writer::new(out, S2C_ROOM_CONFIG_STATE);
                w.u32(*seed);
                w.u8(*biome);
                w.u8(*archetype);
                w.u8(*density);
                w.u8(*map_size);
                w.u8(*weather);
                w.bool(*map_locked);
                w.u8(*intermission_secs);
                w.u8(*ready_count);
                w.u8(*total_players);
            }
            Self::SideChanged {
                player_id,
                new_faction,
            } => {
                let mut w = Writer::new(out, S2C_SIDE_CHANGED);
                w.u16(*player_id);
                w.u8(*new_faction);
            }
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let (mut r, tag) = Reader::new(bytes)?;
        let msg = match tag {
            S2C_WELCOME => Self::Welcome {
                player_id: r.u16()?,
                room_code: sanitize_ascii_array(r.fixed::<ROOM_CODE_LEN>()?),
                seed: r.u32()?,
                biome: r.u8()?,
                archetype: r.u8()?,
                density: r.u8()?,
                map_size: r.u8()?,
                weather: r.u8()?,
                assigned_faction: r.u8()?,
                tick_rate_hz: r.u8()?,
                server_time_ms: r.u32()?,
            },
            S2C_WORLD_SNAPSHOT => {
                let tick = r.u32()?;
                let vanguard_tickets = r.u16()?;
                let dominion_tickets = r.u16()?;
                let match_phase = r.u8()?;
                let cp_count = r.u8()?;
                if (cp_count as usize) > MAX_CPS {
                    return Err(ProtocolError::InvalidField);
                }
                let mut cps = [CpSnap::default(); MAX_CPS];
                for cp in &mut cps {
                    cp.owner = r.u8()?;
                    cp.progress = r.u8()?;
                    cp.contested = r.u8()?;
                }
                let player_count = r.u8()? as usize;
                if player_count > MAX_SNAPSHOT_PLAYERS {
                    return Err(ProtocolError::InvalidField);
                }
                let needed = player_count
                    .checked_mul(REMOTE_PLAYER_SNAP_BYTES)
                    .ok_or(ProtocolError::Truncated)?;
                if r.remaining() < needed {
                    return Err(ProtocolError::Truncated);
                }
                let mut players = Vec::with_capacity(player_count);
                for _ in 0..player_count {
                    players.push(RemotePlayerSnap {
                        player_id: r.u16()?,
                        callsign: sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?),
                        faction: r.u8()?,
                        class_id: r.u8()?,
                        pos: r.vec3()?,
                        vel: r.vec3()?,
                        yaw: r.f32()?,
                        pitch: r.f32()?,
                        state_flags: r.u16()?,
                        hp: r.u16()?,
                        max_hp: r.u16()?,
                        shield: r.u16()?,
                        max_shield: r.u16()?,
                        vehicle_kind: r.u8()?,
                        anim_phase: r.u8()?,
                        kills: r.u16()?,
                        deaths: r.u16()?,
                        score: r.u32()?,
                        ping_ms: r.u16()?,
                    });
                }
                Self::WorldSnapshot {
                    tick,
                    vanguard_tickets,
                    dominion_tickets,
                    match_phase,
                    cp_count,
                    cps,
                    players,
                }
            }
            S2C_REMOTE_FIRE => Self::RemoteFire {
                shooter_id: r.u16()?,
                origin: r.vec3()?,
                dir: r.vec3()?,
                weapon_kind: r.u8()?,
                faction: r.u8()?,
                speed: r.f32()?,
                damage: r.f32()?,
            },
            S2C_HIT_CONFIRM => Self::HitConfirm {
                attacker_id: r.u16()?,
                victim_id: r.u16()?,
                new_hp: r.u16()?,
                new_shield: r.u16()?,
                killed: r.bool()?,
                headshot: r.bool()?,
            },
            S2C_KILL_EVENT => Self::KillEvent {
                killer_id: r.u16()?,
                killer_name: sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?),
                victim_id: r.u16()?,
                victim_name: sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?),
                killer_faction: r.u8()?,
                victim_faction: r.u8()?,
                headshot: r.bool()?,
            },
            S2C_PLAYER_JOINED => Self::PlayerJoined {
                player_id: r.u16()?,
                callsign: sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?),
                faction: r.u8()?,
            },
            S2C_PLAYER_LEFT => Self::PlayerLeft {
                player_id: r.u16()?,
                callsign: sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?),
                faction: r.u8()?,
            },
            S2C_TACTICAL_PING => Self::TacticalPing {
                sender_id: r.u16()?,
                sender_name: sanitize_ascii_array(r.fixed::<CALLSIGN_LEN>()?),
                faction: r.u8()?,
                preset_id: r.u8()?,
            },
            S2C_PONG => Self::Pong {
                client_time_ms: r.u32()?,
                server_time_ms: r.u32()?,
            },
            S2C_MATCH_RESET => Self::MatchReset {
                new_seed: r.u32()?,
                biome: r.u8()?,
                archetype: r.u8()?,
                density: r.u8()?,
                map_size: r.u8()?,
                weather: r.u8()?,
                winner_faction: r.u8()?,
            },
            S2C_ERROR => Self::Error {
                code: r.u8()?,
                message: sanitize_ascii_array(r.fixed::<ERROR_MSG_LEN>()?),
            },
            S2C_ROOM_CONFIG_STATE => Self::RoomConfigState {
                seed: r.u32()?,
                biome: r.u8()?,
                archetype: r.u8()?,
                density: r.u8()?,
                map_size: r.u8()?,
                weather: r.u8()?,
                map_locked: r.bool()?,
                intermission_secs: r.u8()?,
                ready_count: r.u8()?,
                total_players: r.u8()?,
            },
            S2C_SIDE_CHANGED => Self::SideChanged {
                player_id: r.u16()?,
                new_faction: r.u8()?,
            },
            other => return Err(ProtocolError::UnknownTag(other)),
        };
        r.finish()?;
        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_sanitization_enforces_uppercase_32_to_95() {
        let fixed = encode_ascii_fixed::<16>("  alpha_01!~{} \n\t\u{00E9} ");
        assert_eq!(decode_ascii_str(&fixed), "ALPHA_01!");
        for &b in &fixed {
            assert!(b == 0 || (32..=95).contains(&b), "unexpected byte {b}");
        }

        let long = encode_ascii_fixed::<6>("quick-match-room");
        assert_eq!(decode_ascii_str(&long), "QUICK-");

        for preset in CHAT_PRESETS {
            assert!(!preset.is_empty());
            for &b in preset.as_bytes() {
                assert!((32..=95).contains(&b), "preset byte out of range: {b}");
            }
        }
        assert_eq!(chat_preset_text(0), "ATTACK OBJECTIVE");
        assert_eq!(chat_preset_text(4), "GOOD GAME");
        assert_eq!(chat_preset_text(99), "ATTACK OBJECTIVE");
    }

    #[test]
    fn cp_progress_encoding_roundtrips() {
        assert_eq!(CpSnap::progress_from_f32(-1.0), 0);
        assert_eq!(CpSnap::progress_from_f32(0.0), 100);
        assert_eq!(CpSnap::progress_from_f32(1.0), 200);
        assert_eq!(CpSnap::progress_from_f32(f32::NAN), 100);

        let c0 = CpSnap {
            owner: FACTION_DOMINION,
            progress: 0,
            contested: 0,
        };
        assert!((c0.progress_f32() + 1.0).abs() < 1e-5);
        let c1 = CpSnap {
            owner: FACTION_NEUTRAL,
            progress: 100,
            contested: 1,
        };
        assert!(c1.progress_f32().abs() < 1e-5);
        let c2 = CpSnap {
            owner: FACTION_VANGUARD,
            progress: 200,
            contested: 0,
        };
        assert!((c2.progress_f32() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn client_msg_roundtrip_all_variants() {
        let msgs = vec![
            ClientMsg::Join {
                callsign: encode_ascii_fixed("vanguard_1"),
                room_code: encode_ascii_fixed("ab12"),
                faction_pref: FACTION_AUTO,
                class_id: 2,
            },
            ClientMsg::PlayerState {
                seq: 42,
                pos: [12.5, 4.25, -88.75],
                vel: [1.0, -0.5, 7.25],
                yaw: 1.57,
                pitch: -0.25,
                state_flags: STATE_ALIVE | STATE_JETPACK | STATE_FIRING,
                class_id: 4,
                hp: 115,
                shield: 55,
                vehicle_kind: VEHICLE_STARFIGHTER,
                anim_phase: 19,
            },
            ClientMsg::FireEvent {
                seq: 99,
                origin: [1.0, 2.0, 3.0],
                dir: [0.0, 0.0, -1.0],
                weapon_kind: 3,
                faction: FACTION_VANGUARD,
                speed: 240.0,
                damage: 34.5,
            },
            ClientMsg::DamageClaim {
                target_player_id: 7,
                damage: 45,
                headshot: true,
                weapon_kind: 2,
            },
            ClientMsg::CpAction {
                cp_index: 2,
                faction: FACTION_DOMINION,
                delta: 0.25,
            },
            ClientMsg::RespawnReq {
                cp_index: 1,
                class_id: 1,
                faction: FACTION_VANGUARD,
            },
            ClientMsg::ChatPing { preset_id: 3 },
            ClientMsg::Ping {
                client_time_ms: 987_654,
            },
            ClientMsg::RoomConfigReq {
                seed: 43,
                biome: 3,
                archetype: 4,
                density: 1,
                map_size: 1,
                weather: 0,
            },
            ClientMsg::SwitchSideReq {
                target_faction: FACTION_DOMINION,
            },
            ClientMsg::IntermissionReady { ready: true },
        ];

        for msg in msgs {
            let encoded = msg.encode();
            assert!(encoded.len() <= MAX_PACKET_BYTES);
            assert_eq!(encoded[0], PROTOCOL_VERSION);
            let decoded = ClientMsg::decode(&encoded).expect("client roundtrip decode");
            assert_eq!(decoded, msg);

            // Truncation check: every prefix must cleanly fail without panicking
            for cut in 0..encoded.len() {
                assert!(ClientMsg::decode(&encoded[..cut]).is_err());
            }
            // Trailing byte check
            let mut extended = encoded.clone();
            extended.push(0);
            assert_eq!(
                ClientMsg::decode(&extended),
                Err(ProtocolError::TrailingBytes)
            );
        }
    }

    #[test]
    fn server_msg_roundtrip_all_variants() {
        let mut cps = [CpSnap::default(); MAX_CPS];
        cps[0] = CpSnap {
            owner: FACTION_VANGUARD,
            progress: 200,
            contested: 0,
        };
        cps[1] = CpSnap {
            owner: FACTION_NEUTRAL,
            progress: 112,
            contested: 1,
        };
        cps[4] = CpSnap {
            owner: FACTION_DOMINION,
            progress: 0,
            contested: 0,
        };

        let players = vec![
            RemotePlayerSnap {
                player_id: 1,
                callsign: encode_ascii_fixed("ACE ONE"),
                faction: FACTION_VANGUARD,
                class_id: 0,
                pos: [10.0, 2.0, -30.0],
                vel: [0.5, 0.0, -4.0],
                yaw: 0.75,
                pitch: -0.1,
                state_flags: STATE_ALIVE | STATE_SPRINTING,
                hp: 100,
                max_hp: 100,
                shield: 50,
                max_shield: 50,
                vehicle_kind: VEHICLE_FOOT,
                anim_phase: 8,
                kills: 4,
                deaths: 1,
                score: 550,
                ping_ms: 34,
            },
            RemotePlayerSnap {
                player_id: 2,
                callsign: encode_ascii_fixed("DARKWING"),
                faction: FACTION_DOMINION,
                class_id: 1,
                pos: [-40.0, 12.0, 55.0],
                vel: [3.0, 0.0, 2.0],
                yaw: -2.1,
                pitch: 0.05,
                state_flags: STATE_ALIVE | STATE_RIOT_SHIELD,
                hp: 140,
                max_hp: 172,
                shield: 20,
                max_shield: 49,
                vehicle_kind: VEHICLE_HOVER_TANK,
                anim_phase: 22,
                kills: 2,
                deaths: 3,
                score: 300,
                ping_ms: 48,
            },
        ];

        let msgs = vec![
            ServerMsg::Welcome {
                player_id: 3,
                room_code: encode_ascii_fixed("K7M2"),
                seed: 0xDEAD_BEEF,
                biome: 2,
                archetype: 3,
                density: 1,
                map_size: 1,
                weather: 4,
                assigned_faction: FACTION_DOMINION,
                tick_rate_hz: 20,
                server_time_ms: 12_345,
            },
            ServerMsg::WorldSnapshot {
                tick: 600,
                vanguard_tickets: 185,
                dominion_tickets: 172,
                match_phase: MATCH_PHASE_PLAYING,
                cp_count: 5,
                cps,
                players,
            },
            ServerMsg::RemoteFire {
                shooter_id: 1,
                origin: [5.0, 1.5, -10.0],
                dir: [0.0, 0.1, -0.99],
                weapon_kind: 1,
                faction: FACTION_VANGUARD,
                speed: 220.0,
                damage: 26.0,
            },
            ServerMsg::HitConfirm {
                attacker_id: 1,
                victim_id: 2,
                new_hp: 65,
                new_shield: 0,
                killed: false,
                headshot: true,
            },
            ServerMsg::KillEvent {
                killer_id: 1,
                killer_name: encode_ascii_fixed("ACE ONE"),
                victim_id: 2,
                victim_name: encode_ascii_fixed("DARKWING"),
                killer_faction: FACTION_VANGUARD,
                victim_faction: FACTION_DOMINION,
                headshot: true,
            },
            ServerMsg::PlayerJoined {
                player_id: 5,
                callsign: encode_ascii_fixed("ROOKIE"),
                faction: FACTION_VANGUARD,
            },
            ServerMsg::PlayerLeft {
                player_id: 5,
                callsign: encode_ascii_fixed("ROOKIE"),
                faction: FACTION_VANGUARD,
            },
            ServerMsg::TacticalPing {
                sender_id: 1,
                sender_name: encode_ascii_fixed("ACE ONE"),
                faction: FACTION_VANGUARD,
                preset_id: 2,
            },
            ServerMsg::Pong {
                client_time_ms: 5000,
                server_time_ms: 91_200,
            },
            ServerMsg::MatchReset {
                new_seed: 777_777,
                biome: 3,
                archetype: 4,
                density: 1,
                map_size: 2,
                weather: 1,
                winner_faction: FACTION_VANGUARD,
            },
            ServerMsg::Error {
                code: ERR_ROOM_FULL,
                message: encode_ascii_fixed("ROOM IS FULL"),
            },
            ServerMsg::RoomConfigState {
                seed: 43,
                biome: 3,
                archetype: 4,
                density: 1,
                map_size: 1,
                weather: 0,
                map_locked: false,
                intermission_secs: 15,
                ready_count: 1,
                total_players: 2,
            },
            ServerMsg::SideChanged {
                player_id: 2,
                new_faction: FACTION_VANGUARD,
            },
        ];

        for msg in msgs {
            let encoded = msg.encode();
            assert!(encoded.len() <= MAX_PACKET_BYTES);
            assert_eq!(encoded[0], PROTOCOL_VERSION);
            let decoded = ServerMsg::decode(&encoded).expect("server roundtrip decode");
            assert_eq!(decoded, msg);

            for cut in 0..encoded.len() {
                assert!(ServerMsg::decode(&encoded[..cut]).is_err());
            }
            let mut extended = encoded.clone();
            extended.push(1);
            assert_eq!(
                ServerMsg::decode(&extended),
                Err(ProtocolError::TrailingBytes)
            );
        }
    }

    #[test]
    fn decode_rejects_malformed_version_tags_nan_and_fuzz_bytes() {
        assert_eq!(ClientMsg::decode(&[]), Err(ProtocolError::Truncated));
        assert_eq!(ServerMsg::decode(&[1]), Err(ProtocolError::Truncated));
        assert_eq!(
            ClientMsg::decode(&[99, C2S_PING, 0, 0, 0, 0]),
            Err(ProtocolError::UnsupportedVersion(99))
        );
        assert_eq!(
            ServerMsg::decode(&[1, 250]),
            Err(ProtocolError::UnknownTag(250))
        );
        assert_eq!(
            ClientMsg::decode(&vec![1u8; MAX_PACKET_BYTES + 1]),
            Err(ProtocolError::PacketTooLarge)
        );

        // Non-finite float rejection
        let mut bad_cp = ClientMsg::CpAction {
            cp_index: 0,
            faction: 0,
            delta: 0.1,
        }
        .encode();
        let n = bad_cp.len();
        bad_cp[n - 4..n].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(
            ClientMsg::decode(&bad_cp),
            Err(ProtocolError::NonFiniteFloat)
        );

        // Invalid boolean rejection
        let mut bad_dmg = ClientMsg::DamageClaim {
            target_player_id: 2,
            damage: 25,
            headshot: false,
            weapon_kind: 0,
        }
        .encode();
        bad_dmg[6] = 2;
        assert_eq!(
            ClientMsg::decode(&bad_dmg),
            Err(ProtocolError::InvalidBool(2))
        );

        let mut bad_ready = ClientMsg::IntermissionReady { ready: true }.encode();
        bad_ready[2] = 7;
        assert_eq!(
            ClientMsg::decode(&bad_ready),
            Err(ProtocolError::InvalidBool(7))
        );

        let mut bad_cfg = ServerMsg::RoomConfigState {
            seed: 42,
            biome: 1,
            archetype: 2,
            density: 1,
            map_size: 1,
            weather: 0,
            map_locked: false,
            intermission_secs: 12,
            ready_count: 1,
            total_players: 2,
        }
        .encode();
        bad_cfg[11] = 3;
        assert_eq!(
            ServerMsg::decode(&bad_cfg),
            Err(ProtocolError::InvalidBool(3))
        );

        // Deterministic fuzzing across 512 pseudo-random buffers (must never panic)
        let mut state: u64 = 0x5EED_F022_C0DE_CAFE;
        let mut buf = Vec::new();
        for i in 0..512 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let len = (state as usize) % 256;
            buf.clear();
            if i % 2 == 0 {
                buf.push(PROTOCOL_VERSION);
                buf.push(((state >> 8) as u8) % 16);
            }
            while buf.len() < len {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                buf.push((state >> 24) as u8);
            }
            let _ = ClientMsg::decode(&buf);
            let _ = ServerMsg::decode(&buf);
        }
    }
}
